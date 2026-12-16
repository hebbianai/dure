//! The SSH host keys this machine already trusts, as
//! `hmux_ssh_transport::trusted_fingerprints` reads them for the desktop.
//! Every connection, libssh2 or russh, direct or through a route, is pinned to
//! these keys.

use super::refusal::{record, HostRefusal, Reason};
#[cfg(not(windows))]
use hmux_ssh_transport::{SavedAlias, SshEndpoint};
use hmux_ssh_transport::{trusted_fingerprints, KnownHost, Untrusted};

pub(super) use hmux_ssh_transport::keys_of_one_machine;
pub(crate) use hmux_ssh_transport::types_of;

/// The pins for a Host saved as `user` at `endpoint` with what it `reached`
/// through its SSH config alias, which logs in with `auth`.
/// They are looked up as OpenSSH looks them up for it, through that alias when
/// it has one. Only remote Hmux asks, which the Windows build does not have.
#[cfg(not(windows))]
pub(crate) fn host_fingerprints(
    endpoint: &SshEndpoint,
    user: &str,
    auth: &str,
    ssh_config_alias: Option<&str>,
    reached: SavedAlias<'_>,
) -> Result<Vec<String>, String> {
    let saved = super::route::saved_host(endpoint, user, reached, Some(auth));
    super::route::Local::of_user().host_fingerprints(saved, ssh_config_alias)
}

/// The SHA-256 pins of the keys trusted for `known_host`, or why there are
/// none and what the person can do about it.
pub(super) fn fingerprints(known_host: &KnownHost) -> Result<Vec<String>, String> {
    trusted_fingerprints(known_host).map_err(|untrusted| refusal(known_host, false, &untrusted))
}

/// Why `ssh` would not pass a jump host, if it would not. OpenSSH connects to
/// it by itself, so a certificate authority or a `KnownHostsCommand` is enough
/// there.
pub(super) fn jump_host_untrusted(known_host: &KnownHost) -> Option<Untrusted> {
    match trusted_fingerprints(known_host) {
        Ok(_) | Err(Untrusted::ByAuthority | Untrusted::ByCommand) => None,
        Err(untrusted) => Some(untrusted),
    }
}

/// Why no key is trusted for `known_host`, with the way to trust one, as
/// [`Untrusted::reason`] words it. The parts are kept for the app, which words
/// the refusal itself.
pub(super) fn refusal(known_host: &KnownHost, jump_host: bool, why: &Untrusted) -> String {
    let text = format!("{UNTRUSTED_CODE}{}", reason(known_host, jump_host, why));
    record(&text, untrusted(known_host, jump_host, why));
    text
}

/// What a refusal's text starts with, for the app to know it by.
pub(super) const UNTRUSTED_CODE: &str = "remote_hmux_host_untrusted: ";

/// That refusal's sentence, without its code.
pub(super) fn reason(known_host: &KnownHost, jump_host: bool, why: &Untrusted) -> String {
    let entry = &known_host.entry;
    let name = if jump_host {
        format!("the jump host {entry}")
    } else {
        entry.clone()
    };
    why.reason(&name, known_host)
}

/// The parts of that refusal. Each names the command its sentence gives.
pub(super) fn untrusted(known_host: &KnownHost, jump_host: bool, why: &Untrusted) -> HostRefusal {
    let command = known_host.connect.clone();
    let reason = match why {
        Untrusted::Unreadable(detail) => Reason::Unreadable {
            detail: detail.clone(),
        },
        Untrusted::Revoked => Reason::Revoked,
        _ if !known_host.remembers_accepted_keys() => Reason::NotKept {
            connect: command.to_string(),
        },
        Untrusted::ByAuthority => Reason::CertificateAuthority {
            connect: command.asking_for_a_plain_key().to_string(),
        },
        Untrusted::ByCommand => Reason::KnownHostsCommand {
            connect: command.without_known_hosts_command().to_string(),
        },
        Untrusted::Unknown => Reason::Unknown {
            connect: command.to_string(),
        },
    };
    HostRefusal {
        name: known_host.entry.clone(),
        jump_host,
        reason,
    }
}
