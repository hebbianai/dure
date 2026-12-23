//! Why an SSH attach did not produce a usable transport.
//!
//! Every variant names a phase, because the failures a remote attach actually
//! produces are otherwise indistinguishable from each other: `ssh` rejecting a
//! key, the gateway not being installed, and a stalled network all end as a
//! closed channel. A phone that can only say "could not connect" sends its user
//! to the wrong fix.

use crate::route::{ProxyRoute, RouteChange};
use hmux_client::ClientError;
use russh::AlgorithmKind;
use serde::Serialize;
use std::fmt;
use std::io;
use std::sync::Arc;
use std::time::Duration;

#[derive(Clone, Debug)]
pub enum SshTransportError {
    /// The owning I/O thread or its runtime could not be started.
    Runtime(Arc<io::Error>),
    /// No SSH session could be established with the host.
    Connect { target: String, detail: String },
    /// The server answered, and for `kind` offers only algorithms this client
    /// does not use: those `offered`.
    Algorithms {
        target: String,
        kind: &'static str,
        offered: String,
    },
    /// The route an SSH config alias takes to the host could not be followed.
    Route { alias: String, detail: String },
    /// The SSH config no longer defines the alias a Host follows, so OpenSSH
    /// would dial a machine with the alias's own name.
    AliasLost { alias: String, saved_host: String },
    /// The alias leads elsewhere than the Host was saved with, and the person
    /// has not accepted that yet.
    AliasMoved {
        alias: String,
        now: String,
        saved: String,
    },
    /// The alias still leads to the address and machine name the Host was
    /// saved with, but `change` differs in how it gets there, `through` the
    /// proxy it takes now, and nothing proves it is the same machine.
    AliasRerouted {
        alias: String,
        saved: String,
        change: RouteChange,
        through: Option<ProxyRoute>,
    },
    /// The jump host `name` on the way to the host has no key OpenSSH would
    /// accept, so no hop was reached. `reason` names the hop and what the
    /// person does.
    JumpHostUntrusted { name: String, reason: String },
    /// The route started, and did not get past one of its jump hosts.
    JumpHostFailed(FailedJumpHost),
    /// The route to `target` stopped on the way, and nothing proves whether at
    /// one of its jump hosts or at the server itself.
    RouteUnclear { target: String },
    /// The host presented a key that was not pinned. Reported with the host
    /// and the fingerprint it actually offered, because the legitimate reason
    /// to see this — a rebuilt box — is only actionable if you can see what to
    /// re-pin, and with what the person does about it where the client knows
    /// what is on file.
    HostKeyRejected {
        target: String,
        fingerprint: String,
        advice: Option<String>,
    },
    /// The supplied private key could not be decoded (or needs a passphrase).
    PrivateKey { detail: String },
    /// The selected SSH agent could not provide a usable signer.
    Agent { detail: String },
    /// The configured trust file did not contain a key for the exact endpoint.
    KnownHosts { detail: String },
    /// sshd refused the credentials. `agent` says why an automatic login did
    /// not get to all the SSH agent holds.
    Authentication { user: String, agent: Option<String> },
    /// The session opened but the exec request did not.
    Exec { command: String, detail: String },
    /// The command started, and what became of it is not known.
    CommandLost { detail: String },
    /// A phase did not finish inside its budget.
    Timeout {
        phase: &'static str,
        after: Duration,
    },
    /// A command printed more than its caller takes, on both streams together.
    OutputLimit { maximum_bytes: usize },
    /// The Host's listening ports could not be read there.
    PortsUnlisted { detail: String },
    /// The Host's SSH server would not open a connection to `to` for a
    /// forward, while the SSH connection itself stayed up.
    ForwardRefused { to: String, refusal: ForwardRefusal },
    /// Whoever asked for the connection gave it up before it signed in, or before
    /// its command started ([`crate::StillWanted`]).
    NotWanted,
}

/// The jump host a route did not get past, and why.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct FailedJumpHost {
    /// As the person's SSH configuration names it.
    pub name: String,
    pub failure: JumpHostFailure,
}

/// Why a route did not get past a jump host.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum JumpHostFailure {
    /// Its address refused the connection.
    Refused,
    /// Nothing answered in time.
    TimedOut,
    /// Its name has no address.
    NotFound,
    /// No key is trusted for it yet, so nothing was dialled.
    Untrusted,
    /// It showed a host key other than a trusted one.
    HostKey,
    /// It refused the login.
    SignIn,
    /// Anything else, or nothing said why.
    Other,
}

/// What is said where a route stopped and nothing proves at which machine.
pub(crate) const UNCLEAR: &str =
    "it stopped on the way, and it can't be told at which jump host, or whether at the server";

/// The same sentences as the app's row (`settings.backends.next.jumpHost`). One
/// that asks the person to act names the machine again, so that they don't take
/// it for the server.
impl fmt::Display for FailedJumpHost {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self { name, failure } = self;
        match failure {
            JumpHostFailure::Refused => {
                write!(
                    formatter,
                    "the connection to the jump host {name} was refused"
                )
            }
            JumpHostFailure::TimedOut => {
                write!(formatter, "the jump host {name} didn't answer in time")
            }
            JumpHostFailure::NotFound => write!(
                formatter,
                "no address was found for the jump host {name}. Check the name in your SSH config"
            ),
            JumpHostFailure::Untrusted => write!(
                formatter,
                "this computer doesn't trust the host key of the jump host {name}. Connect to \
                 {name} once with ssh to check and accept the key"
            ),
            JumpHostFailure::HostKey => write!(
                formatter,
                "the host key of the jump host {name} doesn't match the one this computer \
                 trusts. Ask whoever runs {name} whether the key was changed"
            ),
            JumpHostFailure::SignIn => write!(
                formatter,
                "the jump host {name} refused the sign-in. Check the user and key your SSH \
                 config uses for {name}"
            ),
            JumpHostFailure::Other => {
                write!(formatter, "the connection stopped at the jump host {name}")
            }
        }
    }
}

/// Why a Host's SSH server would not connect a forward.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ForwardRefusal {
    /// The server does not allow forwarding (`AllowTcpForwarding no`, a
    /// restricted key).
    Prohibited,
    /// Nothing accepted the connection there: the server stopped, or never
    /// listened at that address.
    Unanswered,
    /// Any other reason the server gave.
    Other(String),
}

impl fmt::Display for SshTransportError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotWanted => formatter.write_str("nobody asks for the SSH connection any more"),
            Self::Runtime(source) => {
                write!(
                    formatter,
                    "could not start the Hmux SSH transport: {source}"
                )
            }
            Self::Connect { target, detail } => {
                write!(formatter, "could not reach {target} over SSH: {detail}")
            }
            Self::Algorithms {
                target,
                kind,
                offered,
            } => write!(
                formatter,
                "the SSH server at {target} answered, but offers only {kind} that Dure does \
                 not use: {offered}"
            ),
            Self::Route { alias, detail } => write!(
                formatter,
                "could not follow the route of SSH config alias {alias}: {detail}"
            ),
            Self::AliasLost { alias, .. } => write!(
                formatter,
                "The SSH config no longer has an address for \u{201c}{alias}\u{201d}. Restore it \
                 there, or edit the Host and enter the address by hand"
            ),
            Self::AliasMoved { alias, now, saved } => write!(
                formatter,
                "\u{201c}{alias}\u{201d} in the SSH config now leads to {now}, but this Host was \
                 saved as {saved}. Edit the Host to check the new address and save it"
            ),
            Self::AliasRerouted {
                alias,
                saved,
                change,
                through,
            } => {
                let now = match (change, through) {
                    (RouteChange::Jump, Some(route)) => format!("reaches {saved} through {route}"),
                    (RouteChange::Jump, None) => {
                        format!("reaches {saved} through a different ProxyJump")
                    }
                    (RouteChange::Command, _) => {
                        format!("reaches {saved} through a different ProxyCommand")
                    }
                    (RouteChange::Direct, _) => format!(
                        "reaches {saved} directly, without the ProxyJump or ProxyCommand it used"
                    ),
                    (RouteChange::KnownHostsFiles, _) => {
                        format!("checks the key of {saved} in a different known_hosts file")
                    }
                };
                write!(
                    formatter,
                    "\u{201c}{alias}\u{201d} in the SSH config now {now}, so Dure can't tell \
                     it is the same server. Edit the Host and save it only if you made this change"
                )
            }
            Self::JumpHostUntrusted { reason, .. } => formatter.write_str(reason),
            Self::JumpHostFailed(jump_host) => jump_host.fmt(formatter),
            Self::RouteUnclear { target } => {
                write!(formatter, "could not reach {target} over SSH: {UNCLEAR}")
            }
            Self::HostKeyRejected {
                target,
                fingerprint,
                advice,
            } => {
                write!(
                    formatter,
                    "{target} offered an SSH host key that is not trusted for it"
                )?;
                // Left out where the client could not keep a record of it.
                if !fingerprint.is_empty() {
                    write!(formatter, " ({fingerprint})")?;
                }
                match advice {
                    Some(advice) => write!(formatter, ". {advice}"),
                    None => Ok(()),
                }
            }
            Self::PrivateKey { detail } => {
                write!(formatter, "the SSH private key could not be used: {detail}")
            }
            Self::Agent { detail } => {
                write!(formatter, "the SSH agent could not be used: {detail}")
            }
            Self::KnownHosts { detail } => {
                write!(
                    formatter,
                    "the SSH known-hosts trust could not be used: {detail}"
                )
            }
            Self::Authentication { user, agent } => {
                write!(formatter, "SSH authentication for {user} was refused")?;
                match agent {
                    Some(agent) => write!(formatter, " (SSH agent: {agent})"),
                    None => Ok(()),
                }
            }
            Self::Exec { command, detail } => {
                write!(formatter, "the host refused to run `{command}`: {detail}")
            }
            Self::CommandLost { detail } => {
                write!(formatter, "the remote command did not finish: {detail}")
            }
            Self::Timeout { phase, after } => write!(
                formatter,
                "the SSH transport gave up during {phase} after {after:?}"
            ),
            Self::OutputLimit { maximum_bytes } => write!(
                formatter,
                "the remote command printed more than {maximum_bytes} bytes"
            ),
            // The code says what failed; the detail says why.
            Self::PortsUnlisted { detail } => formatter.write_str(detail),
            Self::ForwardRefused { to, refusal } => match refusal {
                ForwardRefusal::Prohibited => write!(
                    formatter,
                    "the Host's SSH server does not allow forwarding to {to}"
                ),
                ForwardRefusal::Unanswered => {
                    write!(formatter, "nothing on the Host answers at {to}")
                }
                ForwardRefusal::Other(reason) => write!(
                    formatter,
                    "the Host's SSH server would not connect to {to}: {reason}"
                ),
            },
        }
    }
}

impl std::error::Error for SshTransportError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Runtime(source) => Some(source.as_ref()),
            _ => None,
        }
    }
}

/// How much of a server's own list of algorithms a refusal repeats.
const MAX_OFFERED_BYTES: usize = 300;

impl SshTransportError {
    pub(crate) fn runtime(source: io::Error) -> Self {
        Self::Runtime(Arc::new(source))
    }

    /// Why no SSH session began with `target`: the two sides share no
    /// algorithm, or anything else, in the words of `explain`.
    pub(crate) fn not_connected(
        target: String,
        error: &russh::Error,
        explain: impl FnOnce(&russh::Error) -> String,
    ) -> Self {
        let russh::Error::NoCommonAlgo { kind, theirs, .. } = error else {
            return Self::Connect {
                target,
                detail: explain(error),
            };
        };
        let kind = match kind {
            AlgorithmKind::Kex => "key exchanges",
            AlgorithmKind::Key => "host key algorithms",
            AlgorithmKind::Cipher => "ciphers",
            AlgorithmKind::Mac => "message authentication codes",
            AlgorithmKind::Compression => "compression methods",
        };
        // Extensions stand among the key exchanges, and are none.
        let named = theirs
            .iter()
            .filter(|name| !name.starts_with("ext-info-") && !name.starts_with("kex-strict-"));
        let mut offered = named.map(String::as_str).collect::<Vec<_>>().join(", ");
        // The server wrote these.
        offered.retain(|character| character.is_ascii_graphic() || character == ' ');
        offered.truncate(MAX_OFFERED_BYTES);
        Self::Algorithms {
            target,
            kind,
            offered,
        }
    }

    /// The jump host that stopped the route, where one is known to have.
    #[must_use]
    pub fn jump_host(&self) -> Option<FailedJumpHost> {
        match self {
            Self::JumpHostUntrusted { name, .. } => Some(FailedJumpHost {
                name: name.clone(),
                failure: JumpHostFailure::Untrusted,
            }),
            Self::JumpHostFailed(jump_host) => Some(jump_host.clone()),
            _ => None,
        }
    }

    /// A stable code for callers that branch on the failure rather than
    /// display it.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Runtime(_) => "hmux_ssh_runtime_unavailable",
            Self::Connect { .. } => "hmux_ssh_unreachable",
            Self::Algorithms { .. } => "hmux_ssh_algorithms_unsupported",
            Self::Route { .. } => "hmux_ssh_route_unavailable",
            Self::AliasLost { .. } => "hmux_ssh_alias_lost",
            Self::AliasMoved { .. } => "hmux_ssh_alias_moved",
            Self::AliasRerouted { .. } => "hmux_ssh_alias_rerouted",
            Self::JumpHostUntrusted { .. } => "hmux_ssh_jump_host_untrusted",
            Self::JumpHostFailed(_) => "hmux_ssh_jump_host_failed",
            Self::RouteUnclear { .. } => "hmux_ssh_route_unclear",
            Self::HostKeyRejected { .. } => "hmux_ssh_host_key_rejected",
            Self::PrivateKey { .. } => "hmux_ssh_key_unusable",
            Self::Agent { .. } => "hmux_ssh_agent_unavailable",
            Self::KnownHosts { .. } => "hmux_ssh_host_trust_unavailable",
            Self::Authentication { .. } => "hmux_ssh_authentication_refused",
            Self::Exec { .. } => "hmux_ssh_exec_refused",
            Self::CommandLost { .. } => "hmux_ssh_command_lost",
            Self::Timeout { .. } => "hmux_ssh_timed_out",
            Self::NotWanted => "hmux_ssh_not_wanted",
            Self::OutputLimit { .. } => "hmux_ssh_output_too_large",
            Self::PortsUnlisted { .. } => "hmux_ssh_ports_unlisted",
            Self::ForwardRefused { refusal, .. } => match refusal {
                ForwardRefusal::Prohibited => "hmux_ssh_forward_prohibited",
                ForwardRefusal::Unanswered => "hmux_ssh_forward_unanswered",
                ForwardRefusal::Other(_) => "hmux_ssh_forward_refused",
            },
        }
    }
}

impl From<SshTransportError> for ClientError {
    fn from(error: SshTransportError) -> Self {
        ClientError::Transport {
            code: error.code(),
            message: error.to_string(),
        }
    }
}
