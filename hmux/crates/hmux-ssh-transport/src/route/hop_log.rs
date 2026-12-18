//! Where a jump chain stopped, read from what each hop's `ssh` logged.
//!
//! Every hop of a chain is an `ssh` of its own with a log of its own
//! (`chain`), so what one of them says is never taken for another's. OpenSSH
//! logs in to them in order and each carries the next one's connection, so the
//! chain stopped at the first hop it did not get past. Why is in that hop's
//! own log, or, where nothing reached it, in the log of the hop before it.
//!
//! A jump host is named only where a log proves that it was the one: naming
//! another machine is worse than naming none. A hop that rides on a connection
//! the person has open already (`ControlPath`) logs neither a dial nor a
//! login, so some chains stop where no log tells ([`Stopped::Unclear`]).
//!
//! The logs are OpenSSH's, in its fixed English words. They hold accounts and
//! addresses, and text a server sent, so nothing of them leaves this module:
//! it answers with a hop's name in the person's own configuration and a kind of
//! failure.

use crate::error::{FailedJumpHost, JumpHostFailure, UNCLEAR};
use std::fmt;
use std::fs::File;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// How much of a log is read: its start, where a hop dials and logs in. That
/// is a few kilobytes.
const MAX_LOG_BYTES: u64 = 256 * 1024;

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
    /// Past every jump host: the last one did not get through to the server.
    Server(JumpHostFailure),
    /// At one of the jump hosts, and no log proves which.
    Unclear,
}

impl Stopped {
    /// A route with nothing in its way that brought nothing from the server by
    /// the time it was `waiting` for, or ended first.
    pub(super) fn at_the_server(waiting: bool) -> Self {
        Self::Server(unexplained(waiting))
    }
}

impl fmt::Display for Stopped {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::JumpHost(jump_host) => jump_host.fmt(formatter),
            Self::Unclear => formatter.write_str(UNCLEAR),
            Self::Server(failure) => formatter.write_str(match failure {
                JumpHostFailure::Refused => "the connection was refused",
                JumpHostFailure::TimedOut => "the server did not answer in time",
                JumpHostFailure::NotFound => "the last jump host finds no address for it",
                _ => "the route closed before the server answered",
            }),
        }
    }
}

/// Where the chain of `hops` stopped. `waiting` where it is still running: the
/// hop it is at has not answered yet, rather than given up.
pub(super) fn stopped(hops: &[HopLog], waiting: bool) -> Stopped {
    let proofs: Vec<Proof> = hops.iter().map(Proof::read).collect();
    let at = |at: usize, failure: JumpHostFailure| {
        hops.get(at).map_or(Stopped::Server(failure), |hop| {
            Stopped::JumpHost(FailedJumpHost {
                name: hop.name.clone(),
                failure,
            })
        })
    };
    for (index, proof) in proofs.iter().enumerate() {
        let later = &proofs[index + 1..];
        match *proof {
            Proof::Failed(failure) => return at(index, failure),
            Proof::CouldNotCarry(failure) => return at(index + 1, failure),
            Proof::Tried => {
                // A later hop that gave up waiting was waiting for this one.
                let gave_up = later.contains(&Proof::Failed(JumpHostFailure::TimedOut));
                return at(index, unexplained(waiting || gave_up));
            }
            Proof::None if !later.iter().any(Proof::heard_a_server) => return Stopped::Unclear,
            Proof::GotPast | Proof::None => {}
        }
    }
    Stopped::at_the_server(waiting)
}

/// Why nothing came through where no log says why: it was waited for, or the
/// connection ended.
fn unexplained(waiting: bool) -> JumpHostFailure {
    if waiting {
        JumpHostFailure::TimedOut
    } else {
        JumpHostFailure::Other
    }
}

/// What one hop's log proves.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Proof {
    /// It failed itself.
    Failed(JumpHostFailure),
    /// It logged in, and could not connect on to the next one.
    CouldNotCarry(JumpHostFailure),
    /// It logged in, or the connection it shares reached the next one.
    GotPast,
    /// It dialled, or started the hop before it, and nothing after that.
    Tried,
    /// Nothing about where the chain is.
    None,
}

impl Proof {
    fn read(hop: &HopLog) -> Self {
        let log = read_log(&hop.path);
        let lines = || log.lines().map(str::trim).filter(|line| !line.is_empty());
        let says = |starts: &[&str]| {
            lines().any(|line| starts.iter().any(|start| line.starts_with(start)))
        };
        if let Some(proof) = lines().find_map(failed) {
            proof
        } else if says(&[
            "Authenticated to ",
            "debug1: mux_client_request_stdio_fwd: master session id: ",
        ]) {
            Self::GotPast
        } else if says(&[
            "debug1: Connecting to ",
            "debug1: Executing proxy command: ",
            // It looked for a connection to share, and found none.
            "debug1: Control socket ",
            "Control socket ",
        ]) || (!hop.may_share && lines().next().is_some())
        {
            Self::Tried
        } else {
            Self::None
        }
    }

    /// Whether the hop talked to its own server, so every hop before it
    /// carried it there.
    fn heard_a_server(&self) -> bool {
        matches!(
            self,
            Self::GotPast
                | Self::CouldNotCarry(_)
                | Self::Failed(JumpHostFailure::HostKey | JumpHostFailure::SignIn)
        )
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

/// What `line` of a hop's log proves about a failure, if anything.
fn failed(line: &str) -> Option<Proof> {
    if let Some((_, why)) = line
        .strip_prefix("channel ")
        .and_then(|line| line.split_once(": open failed: "))
    {
        return Some(match why.strip_prefix("connect failed: ") {
            Some(why) => Proof::CouldNotCarry(reason(why)),
            // Its server forbids forwarding, or has no room for it.
            None => Proof::Failed(JumpHostFailure::Other),
        });
    }
    let failure = if line == "Host key verification failed." {
        JumpHostFailure::HostKey
    } else if line.contains(": Permission denied (")
        || line.ends_with(": Too many authentication failures")
    {
        JumpHostFailure::SignIn
    } else if line.starts_with("Timeout, server ")
        || (line.starts_with("Connection ") && line.contains(" timed out"))
    {
        JumpHostFailure::TimedOut
    } else if let Some(why) = line.strip_prefix("ssh: ") {
        // `ssh: connect to host …` and `ssh: Could not resolve hostname …`.
        reason(why)
    } else if lost_its_server(line) {
        JumpHostFailure::Other
    } else {
        return None;
    };
    Some(Proof::Failed(failure))
}

/// Whether `line` says that the hop's server ended the connection. Over
/// another hop `ssh` knows no address for it, and the hop before it may have
/// ended instead.
fn lost_its_server(line: &str) -> bool {
    let closed = ["Connection closed by ", "Connection reset by "]
        .iter()
        .any(|start| line.starts_with(start));
    (closed && !line.contains(" by UNKNOWN port "))
        || (line.starts_with("Connection to ") && line.ends_with(" closed by remote host."))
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
    const LOGGED_IN: &str = "Authenticated to 10.0.0.5 ([10.0.0.5]:22) using \"publickey\".\n";
    const LOGGED_IN_THROUGH: &str = "Authenticated to 10.0.0.6 (via proxy) using \"publickey\".\n";
    /// What a hop says once the one before it is gone.
    const LEFT_ALONE: &str = "kex_exchange_identification: Connection closed by remote host\r\n\
                              Connection closed by UNKNOWN port 65535\r\n";
    const KEY_CHANGED: &str = "@    WARNING: REMOTE HOST IDENTIFICATION HAS CHANGED!     @\r\n\
                               Host key for b has changed and you have requested strict checking.\r\n\
                               Host key verification failed.\r\n";
    const DENIED: &str = "dev@10.0.0.6: Permission denied (publickey).\r\n";

    /// Where a chain of hops named `a`, `b`, … stopped, by what each logged.
    /// `a` has a connection to share where `may_share`.
    fn stopped_at(logs: &[&str], waiting: bool, may_share: bool) -> Stopped {
        let directory = tempfile::tempdir().unwrap();
        let hops: Vec<HopLog> = logs
            .iter()
            .zip(["a", "b", "c"])
            .enumerate()
            .map(|(at, (log, name))| {
                let path = directory.path().join(name);
                std::fs::write(&path, log).unwrap();
                HopLog {
                    name: name.into(),
                    path,
                    may_share: at > 0 || may_share,
                }
            })
            .collect();
        stopped(&hops, waiting)
    }

    fn at(name: &str, failure: JumpHostFailure) -> Stopped {
        Stopped::JumpHost(FailedJumpHost {
            name: name.into(),
            failure,
        })
    }

    #[test]
    fn names_the_hop_that_failed_first_and_why() {
        let dials = |said: &str| format!("{DIALS}{said}");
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
            // It ended, and nothing says why.
            ("", Other),
        ] {
            assert_eq!(
                stopped_at(&[&dials(said), &left_alone], false, false),
                at("a", failure),
                "{said}"
            );
        }
    }

    /// The second hop is dialled from the first one's server, which says how
    /// that went; what happens on the connection the second one logs itself.
    #[test]
    fn names_a_later_hop_once_the_ones_before_it_carried_the_way_there() {
        let logged_in = |said: &str| format!("{DIALS}{LOGGED_IN}{said}");
        let left_alone = format!("{THROUGH}{LEFT_ALONE}");
        for (why, stopped) in [
            ("connect failed: Connection refused", at("b", Refused)),
            ("connect failed: Connection timed out", at("b", TimedOut)),
            (
                "connect failed: Temporary failure in name resolution",
                at("b", NotFound),
            ),
            // The first one's server is what stands in the way.
            ("administratively prohibited: open failed", at("a", Other)),
            ("resource shortage", at("a", Other)),
        ] {
            let first = logged_in(&format!(
                "channel 0: open failed: {why}\r\nstdio forwarding failed\r\n"
            ));
            assert_eq!(stopped_at(&[&first, &left_alone], false, false), stopped);
        }
        let ended = logged_in("Killed by signal 1.\r\n");
        for (said, stopped) in [
            (KEY_CHANGED, at("b", HostKey)),
            (DENIED, at("b", SignIn)),
            (LEFT_ALONE, at("b", Other)),
        ] {
            let second = format!("{THROUGH}{said}");
            assert_eq!(stopped_at(&[&ended, &second], false, false), stopped);
        }
        // The first one lost its server after the login.
        for (lost, failure) in [
            ("Connection to 10.0.0.5 closed by remote host.\r\n", Other),
            ("Timeout, server 10.0.0.5 not responding.\r\n", TimedOut),
        ] {
            assert_eq!(
                stopped_at(&[&logged_in(lost), &left_alone], false, false),
                at("a", failure)
            );
        }
    }

    #[test]
    fn a_hop_that_says_nothing_while_it_is_waited_for_did_not_answer_in_time() {
        let logged_in = format!("{DIALS}{LOGGED_IN}");
        assert_eq!(
            stopped_at(&[DIALS, THROUGH], true, false),
            at("a", TimedOut)
        );
        assert_eq!(
            stopped_at(&[&logged_in, THROUGH], true, false),
            at("b", TimedOut)
        );
        // The person's own ConnectTimeout: the last hop gives up first, and
        // ends the silent one before it.
        let gave_up = format!("{THROUGH}Connection timed out during banner exchange\r\n");
        assert_eq!(
            stopped_at(&[DIALS, &gave_up], false, false),
            at("a", TimedOut)
        );
        assert_eq!(
            stopped_at(&[&logged_in, &gave_up], false, false),
            at("b", TimedOut)
        );
        // Some releases log nothing while they look a name up.
        let looking_up = "debug1: OpenSSH_9.6p1\n";
        assert_eq!(
            stopped_at(&[looking_up, THROUGH], true, false),
            at("a", TimedOut)
        );
    }

    #[test]
    fn a_hop_on_a_shared_connection_is_named_only_where_a_log_proves_it() {
        let shares = "debug1: OpenSSH_9.6p1\ndebug1: Reading configuration data /p\n";
        let left_alone = format!("{THROUGH}{LEFT_ALONE}");
        let reached =
            format!("{shares}debug1: mux_client_request_stdio_fwd: master session id: 4\n");
        assert_eq!(
            stopped_at(&[&reached, THROUGH], true, true),
            at("b", TimedOut)
        );
        for said in [KEY_CHANGED, DENIED] {
            let second = format!("{THROUGH}{said}");
            let Stopped::JumpHost(jump_host) = stopped_at(&[shares, &second], false, true) else {
                panic!("the second hop talked to its server");
            };
            assert_eq!(jump_host.name, "b");
        }
        // It found no connection to share.
        for alone in [
            "debug1: Control socket \"/cm\" does not exist\n",
            "Control socket connect(/cm): Connection refused\r\n",
        ] {
            assert_eq!(
                stopped_at(&[&format!("{shares}{alone}"), THROUGH], true, true),
                at("a", TimedOut)
            );
        }
        // The first hop's server may forbid forwarding, or the second one
        // refuse it; or either may be the one that is waited for.
        let refused =
            format!("{shares}Stdio forwarding request failed: Session open refused by peer\r\n");
        for (first, second, waiting) in [
            (refused.as_str(), left_alone.as_str(), false),
            (shares, THROUGH, true),
            // Their `ssh` never started.
            ("", "", false),
        ] {
            assert_eq!(
                stopped_at(&[first, second], waiting, true),
                Stopped::Unclear,
                "{first}"
            );
        }
    }

    #[test]
    fn a_server_past_every_hop_is_not_a_jump_host_that_failed() {
        let first = format!("{DIALS}{LOGGED_IN}");
        let last = format!("{THROUGH}{LOGGED_IN_THROUGH}");
        let refused = format!(
            "{last}channel 0: open failed: connect failed: Connection refused\r\n\
             stdio forwarding failed\r\n"
        );
        for (last, waiting, failure) in [(&refused, false, Refused), (&last, true, TimedOut)] {
            assert_eq!(
                stopped_at(&[&first, last], waiting, false),
                Stopped::Server(failure)
            );
        }
    }
}
