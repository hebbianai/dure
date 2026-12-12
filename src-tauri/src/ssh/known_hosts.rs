//! The SSH host keys this machine already trusts.
//!
//! Dure never trusts a host key on first use. It accepts the keys OpenSSH
//! would accept without asking: those filed under the Host's name in the
//! known_hosts files `ssh` reads for it (`hmux_ssh_transport::KnownHost`),
//! less the revoked ones. Every connection, libssh2 or russh, direct or
//! through a route, is pinned to these keys.
//!
//! `ssh-keygen -F` finds the lines, so hashed names and patterns match as they
//! do for `ssh`. One thing `ssh` accepts is not: a host certificate, which
//! neither SSH client here can check. A Host trusted only through its
//! certificate authority is refused with a way to add its own key.

use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use base64::Engine;
#[cfg(not(windows))]
use hmux_ssh_transport::SshEndpoint;
use hmux_ssh_transport::{ConnectCommand, KnownHost};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::Command;
use std::sync::{LazyLock, Mutex, PoisonError};

/// The pins for a Host registered at `host:port`, looked up as OpenSSH looks
/// them up for it, through its SSH config alias when it has one. Only remote
/// Hmux asks, which the Windows build does not have.
#[cfg(not(windows))]
pub(crate) fn host_fingerprints(
    host: &str,
    port: u16,
    ssh_config_alias: Option<&str>,
) -> Result<Vec<String>, String> {
    let endpoint = SshEndpoint {
        host: host.to_string(),
        port,
    };
    super::route::Local::of_user().host_fingerprints(&endpoint, ssh_config_alias)
}

/// What a person does about a Host that offers another key than the trusted
/// one. OpenSSH itself names the line to remove from known_hosts.
pub(crate) fn changed_key_remedy(connect: &ConnectCommand) -> String {
    format!(
        "If its key changed on purpose, run `{connect}`: OpenSSH names the known_hosts line to \
         remove, and running it again lets you check and accept the new key"
    )
}

/// One public key as known_hosts writes it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
struct HostKey {
    /// Such as `ssh-ed25519`.
    key_type: String,
    /// The key itself, in base64.
    blob: String,
    fingerprint: String,
}

impl HostKey {
    /// `None` for a key that does not decode, which OpenSSH skips too.
    fn new(key_type: &str, blob: &str) -> Option<Self> {
        let key = STANDARD.decode(blob).ok()?;
        Some(Self {
            key_type: key_type.to_string(),
            blob: blob.to_string(),
            fingerprint: format!("SHA256:{}", STANDARD_NO_PAD.encode(Sha256::digest(key))),
        })
    }
}

/// What the known_hosts lines for one Host say.
#[derive(Debug, Default, PartialEq)]
struct Entries {
    keys: BTreeSet<HostKey>,
    revoked: BTreeSet<HostKey>,
    /// A certificate authority vouches for the Host.
    authority: bool,
}

impl Entries {
    /// Adds the lines `ssh-keygen -F` printed.
    fn read(&mut self, output: &str) {
        for line in output.lines() {
            let mut fields = line.split_whitespace().peekable();
            let marker = fields.next_if(|field| field.starts_with('@'));
            let (Some(name), Some(key_type), Some(blob)) =
                (fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            if name.starts_with('#') {
                continue;
            }
            match marker {
                Some("@cert-authority") => self.authority = true,
                Some("@revoked") => self.revoked.extend(HostKey::new(key_type, blob)),
                // A marker OpenSSH does not know makes the line invalid.
                Some(_) => {}
                None => self.keys.extend(HostKey::new(key_type, blob)),
            }
        }
    }
}

/// The SHA-256 pins of the keys trusted for `known_host`, or why there are
/// none and what the person can do about it.
pub(super) fn fingerprints(known_host: &KnownHost) -> Result<Vec<String>, String> {
    let mut entries = Entries::default();
    for file in known_host.user_files.iter().chain(&known_host.global_files) {
        if file.is_file() {
            entries.read(&search(&known_host.entry, file)?);
        }
    }
    let Entries {
        mut keys,
        mut revoked,
        authority,
    } = entries;
    if let Some(file) = &known_host.revoked_keys {
        revoked.extend(listed_as_revoked(&keys, file)?);
    }
    let known = !keys.is_empty();
    keys.retain(|key| !revoked.contains(key));
    if keys.is_empty() {
        return Err(refusal(known_host, known, authority));
    }
    remember_types(&keys);
    Ok(keys.into_iter().map(|key| key.fingerprint).collect())
}

/// The lines of `file` that name `entry`, as OpenSSH matches them.
fn search(entry: &str, file: &Path) -> Result<String, String> {
    let output = Command::new("ssh-keygen")
        .args(["-F", entry, "-f"])
        .arg(file)
        .output()
        .map_err(|error| untrusted(format!("could not inspect known_hosts: {error}")))?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The `keys` that `RevokedHostKeys` lists. OpenSSH refuses every host while
/// it cannot read that file, and so does this.
fn listed_as_revoked(keys: &BTreeSet<HostKey>, file: &Path) -> Result<Vec<HostKey>, String> {
    let unreadable = |reason: String| {
        untrusted(format!(
            "the SSH config's RevokedHostKeys file {} could not be checked: {reason}",
            file.display()
        ))
    };
    let contents = fs::read(file).map_err(|error| unreadable(error.to_string()))?;
    if contents.starts_with(b"SSHKRL\n\0") {
        let mut revoked = Vec::new();
        for key in keys {
            if in_revocation_list(key, file).map_err(unreadable)? {
                revoked.push(key.clone());
            }
        }
        return Ok(revoked);
    }
    // Otherwise it is a list of public keys, one on each line.
    let text = String::from_utf8_lossy(&contents);
    let listed = text
        .lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(str::split_whitespace)
        .collect::<BTreeSet<_>>();
    Ok(keys
        .iter()
        .filter(|key| listed.contains(key.blob.as_str()))
        .cloned()
        .collect())
}

/// Whether OpenSSH's binary revocation list holds `key`.
fn in_revocation_list(key: &HostKey, list: &Path) -> Result<bool, String> {
    let mut file = tempfile::NamedTempFile::new().map_err(|error| error.to_string())?;
    writeln!(file, "{} {}", key.key_type, key.blob).map_err(|error| error.to_string())?;
    let output = Command::new("ssh-keygen")
        .args(["-Q", "-f"])
        .arg(list)
        .arg(file.path())
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        Ok(false)
    } else if String::from_utf8_lossy(&output.stdout).contains("REVOKED") {
        Ok(true)
    } else {
        Err(String::from_utf8_lossy(&output.stderr).trim().to_string())
    }
}

/// Why no key is trusted for `known_host`, with the way to trust one. That is
/// OpenSSH's own prompt, where a person compares the key before accepting it.
fn refusal(known_host: &KnownHost, known: bool, authority: bool) -> String {
    let KnownHost { entry, connect, .. } = known_host;
    if known {
        return untrusted(format!(
            "every key known for {entry} is marked as revoked on this computer. Ask whoever \
             runs the server for its new key"
        ));
    }
    if !known_host.remembers_accepted_keys() {
        return untrusted(format!(
            "the SSH config keeps no known_hosts file for {entry}, so a key you accept would be \
             forgotten. Set UserKnownHostsFile to a real file for it, then connect once with \
             `{connect}`, check and accept its host key, and try again"
        ));
    }
    if authority {
        let connect = connect.clone().asking_for_a_plain_key();
        return untrusted(format!(
            "{entry} is trusted only through a certificate authority, which Dure cannot check \
             yet. Connect once with `{connect}`, check and accept the server's own key, then \
             try again"
        ));
    }
    untrusted(format!(
        "{entry} has no enrolled known_hosts key. Connect once with `{connect}`, check and \
         accept its host key, then try again"
    ))
}

fn untrusted(reason: String) -> String {
    format!("remote_hmux_host_untrusted: {reason}")
}

/// The type of each key a lookup has read, by fingerprint, and `None` for a
/// pin no lookup found. Pins travel as fingerprints, which do not say what to
/// ask the server for. A fingerprint names one key for good, so an entry
/// never goes stale.
static KEY_TYPES: LazyLock<Mutex<HashMap<String, Option<String>>>> = LazyLock::new(Mutex::default);

fn remember_types(keys: &BTreeSet<HostKey>) {
    let types = keys
        .iter()
        .map(|key| (key.fingerprint.clone(), Some(key.key_type.clone())));
    KEY_TYPES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .extend(types);
}

/// The types of the keys `pins` names, for the endpoint to be asked for first.
/// `look_up` reads the Host's known_hosts again when a pin is new to this
/// process, such as one saved with a session before a restart.
pub(crate) fn types_of(pins: &[String], look_up: impl FnOnce()) -> Vec<String> {
    let known = |pin: &String| {
        KEY_TYPES
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(pin)
    };
    if !pins.iter().all(known) {
        look_up();
    }
    let mut types = KEY_TYPES.lock().unwrap_or_else(PoisonError::into_inner);
    pins.iter()
        .filter_map(|pin| types.entry(pin.clone()).or_default().clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELLO: &str = "SHA256:LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ";

    #[test]
    fn known_hosts_lines_are_told_apart_by_their_marker() {
        let mut entries = Entries::default();
        entries.read(
            "# Host db.corp found: line 1 CA\n\
             @cert-authority *.corp ssh-rsa d29ybGQ=\n\
             # Host db.corp found: line 2 REVOKED\n\
             @revoked *.corp ssh-dss d29ybGQ=\n\
             # Host db.corp found: line 3\n\
             db.corp ssh-ed25519 aGVsbG8= a comment\n\
             db.corp ssh-ed25519 aGVsbG8=\n\
             db.corp ssh-ed25519 not*base64\n\
             @future db.corp ssh-ed25519 d29ybGQ=\n",
        );
        assert!(entries.authority);
        let keys = entries.keys.iter().collect::<Vec<_>>();
        assert_eq!(keys.len(), 1, "{keys:?}");
        assert_eq!(
            (keys[0].key_type.as_str(), keys[0].fingerprint.as_str()),
            ("ssh-ed25519", HELLO)
        );
        assert_eq!(
            entries.revoked,
            BTreeSet::from([HostKey::new("ssh-dss", "d29ybGQ=").unwrap()])
        );
    }

    #[test]
    fn a_pin_saved_before_a_restart_is_looked_up_once() {
        let saved = vec!["SHA256:saved-before-the-restart".to_string()];
        let mut lookups = 0;
        let found = types_of(&saved, || {
            lookups += 1;
            remember_types(&BTreeSet::from([HostKey {
                key_type: "ssh-rsa".into(),
                blob: String::new(),
                fingerprint: saved[0].clone(),
            }]));
        });
        assert_eq!((found, lookups), (vec!["ssh-rsa".to_string()], 1));
        assert_eq!(types_of(&saved, || unreachable!()), ["ssh-rsa"]);

        // One that known_hosts no longer holds is not looked for every time.
        let dropped = vec!["SHA256:no-longer-in-known-hosts".to_string()];
        assert!(types_of(&dropped, || {}).is_empty());
        assert!(types_of(&dropped, || unreachable!()).is_empty());
    }
}
