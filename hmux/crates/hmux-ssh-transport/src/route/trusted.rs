//! The SSH host keys this machine already trusts.
//!
//! Dure never trusts a host key on first use. It accepts the keys OpenSSH
//! would accept without asking: those filed under the Host's name in the
//! known_hosts files `ssh` reads for it ([`KnownHost`]), less the revoked
//! ones. The desktop pins every connection to these keys, and `hmux pair`
//! takes a server's key only if it is one of them.
//!
//! A key a person accepted in Dure is kept in Dure's own file
//! ([`KnownHost::accepted_in_dure`]). It only fills a gap: it counts while the
//! person's files hold no key for the name once revoked keys are taken out,
//! and their revoked keys hold for it too. Where their files hold another
//! key, theirs are the keys, and the server showing Dure's reads as changed.
//!
//! `ssh-keygen -F` finds the lines, so hashed names and patterns match as they
//! do for `ssh`. One thing `ssh` accepts is not: a host certificate, which
//! neither SSH client here can check. A Host trusted only through its
//! certificate authority is refused with a way to add its own key.

use super::known_host::KnownHost;
use super::process;
use super::rejected::ShownKey;
use base64::Engine as _;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use sha2::{Digest as _, Sha256};
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::Duration;

/// `ssh-keygen` only reads one local file.
const KEYGEN_TIMEOUT: Duration = Duration::from_secs(5);
/// Every line of one name, in a file a person may have kept for years.
const MAX_KEYGEN_OUTPUT_BYTES: usize = 4 * 1024 * 1024;

/// One public key as known_hosts writes it.
#[derive(Clone, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct HostKey {
    /// Such as `ssh-ed25519`.
    pub key_type: String,
    /// The key itself, in base64.
    pub blob: String,
    /// `SHA256:` and the key's digest in unpadded base64.
    pub fingerprint: String,
}

impl HostKey {
    /// `None` for a key that does not decode or is not of the type its line
    /// claims. OpenSSH skips both.
    fn new(key_type: &str, blob: &str) -> Option<Self> {
        Self::from_wire(&STANDARD.decode(blob).ok()?).filter(|key| key.key_type == key_type)
    }

    /// The key a server sent, which starts with its type.
    #[must_use]
    pub fn from_wire(key: &[u8]) -> Option<Self> {
        let (length, rest) = key.split_first_chunk::<4>()?;
        let length = usize::try_from(u32::from_be_bytes(*length)).ok()?;
        Some(Self {
            key_type: std::str::from_utf8(rest.get(..length)?).ok()?.to_string(),
            blob: STANDARD.encode(key),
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

/// Why no key is trusted for a Host.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Untrusted {
    /// Nothing says anything about it.
    Unknown,
    /// Every key known for it is revoked.
    Revoked,
    /// A certificate authority vouches for it, which only `ssh` can check.
    ByAuthority,
    /// A `KnownHostsCommand` may vouch for it, which only `ssh` runs.
    ByCommand,
    /// What OpenSSH trusts could not be read.
    Unreadable(String),
}

impl Untrusted {
    /// Why no key is trusted for `name`, with the way to trust one. That is
    /// OpenSSH's own prompt, where a person compares the key before accepting
    /// it.
    #[must_use]
    pub fn reason(&self, name: &str, known_host: &KnownHost) -> String {
        let connect = known_host.connect.clone();
        match self {
            Self::Unreadable(reason) => format!("no key could be trusted for {name}: {reason}"),
            Self::Revoked => format!(
                "every key known for {name} is marked as revoked on this computer. Ask whoever \
                 runs the server for its new key"
            ),
            _ if !known_host.remembers_accepted_keys() => format!(
                "the SSH config keeps no known_hosts file for {name}, so a key you accept would \
                 be forgotten. Put a real file first in its UserKnownHostsFile, then connect once \
                 with `{connect}`, check and accept its host key, and try again"
            ),
            Self::ByAuthority => format!(
                "{name} is trusted only through a certificate authority, which Dure cannot check \
                 yet. Connect once with `{}`, check and accept the server's own key, then try \
                 again",
                connect.asking_for_a_plain_key()
            ),
            Self::ByCommand => format!(
                "{name} has no enrolled known_hosts key, and Dure does not run the SSH config's \
                 KnownHostsCommand. Connect once with `{}`, check and accept its host key, then \
                 try again",
                connect.without_known_hosts_command()
            ),
            Self::Unknown => format!(
                "{name} has no enrolled known_hosts key. Connect once with `{connect}`, check and \
                 accept its host key, then try again"
            ),
        }
    }
}

/// The keys OpenSSH would accept for `known_host` without asking, or, where
/// it would accept none, the ones a person accepted in Dure.
fn accepted_keys(known_host: &KnownHost) -> Result<BTreeSet<HostKey>, Untrusted> {
    let mut entries = Entries::of(&known_host.entry, known_host)?;
    if entries.keys.is_empty() {
        // Filed under this exact name, a key accepted in Dure comes before the
        // keys filed without the port, as one accepted with `ssh` would.
        let accepted = accepted_in_dure(known_host, &entries.revoked)?;
        if !accepted.is_empty() {
            remember_types(&accepted);
            return Ok(accepted);
        }
        // Filed before its port was, or for every port of the machine.
        if let Some(bare) = &known_host.entry_without_port {
            let without_port = Entries::of(bare, known_host)?;
            entries.keys = without_port.keys;
            entries.revoked.extend(without_port.revoked);
            entries.authority |= without_port.authority;
        }
    }
    let Entries {
        mut keys,
        mut revoked,
        authority,
    } = entries;
    if let Some(file) = &known_host.revoked_keys {
        revoked.extend(listed_as_revoked(&keys, file).map_err(Untrusted::Unreadable)?);
    }
    let known = !keys.is_empty();
    keys.retain(|key| !revoked.contains(key));
    if keys.is_empty() {
        keys = accepted_in_dure(known_host, &revoked)?;
    }
    if !keys.is_empty() {
        remember_types(&keys);
        return Ok(keys);
    }
    Err(match (known, authority, known_host.known_hosts_command) {
        (true, ..) => Untrusted::Revoked,
        (_, true, _) => Untrusted::ByAuthority,
        (.., true) => Untrusted::ByCommand,
        _ => Untrusted::Unknown,
    })
}

/// The keys a person accepted in Dure for `known_host`, filed under its exact
/// name, less those revoked: in `revoked`, in Dure's file, under the name
/// without its port, or in its list of revoked keys.
fn accepted_in_dure(
    known_host: &KnownHost,
    revoked: &BTreeSet<HostKey>,
) -> Result<BTreeSet<HostKey>, Untrusted> {
    let Some(file) = &known_host.accepted_in_dure else {
        return Ok(BTreeSet::new());
    };
    let Entries {
        mut keys,
        revoked: revoked_there,
        ..
    } = Entries::in_files(&known_host.entry, [file])?;
    if keys.is_empty() {
        return Ok(keys);
    }
    if let Some(bare) = &known_host.entry_without_port {
        let without_port = Entries::of(bare, known_host)?;
        keys.retain(|key| !without_port.revoked.contains(key));
    }
    if let Some(list) = &known_host.revoked_keys {
        let listed = listed_as_revoked(&keys, list).map_err(Untrusted::Unreadable)?;
        keys.retain(|key| !listed.contains(key));
    }
    keys.retain(|key| !revoked.contains(key) && !revoked_there.contains(key));
    Ok(keys)
}

/// Whether Dure's file holds keys for `known_host` that the person's own files
/// stand in for now: a key of theirs is filed under the same name, once
/// revoked keys are taken out. Such a line is retired, never to fill a gap
/// again when theirs goes.
pub fn superseded_in_dure(known_host: &KnownHost) -> Result<bool, Untrusted> {
    let Some(file) = known_host
        .accepted_in_dure
        .as_ref()
        .filter(|file| file.is_file())
    else {
        return Ok(false);
    };
    if Entries::in_files(&known_host.entry, [file])?
        .keys
        .is_empty()
    {
        return Ok(false);
    }
    let Entries {
        mut keys, revoked, ..
    } = Entries::of(&known_host.entry, known_host)?;
    if let Some(list) = &known_host.revoked_keys {
        let listed = listed_as_revoked(&keys, list).map_err(Untrusted::Unreadable)?;
        keys.retain(|key| !listed.contains(key));
    }
    keys.retain(|key| !revoked.contains(key));
    Ok(!keys.is_empty())
}

/// Whether `file` holds a key filed under `name`.
#[must_use]
pub fn filed_in(name: &str, file: &Path) -> bool {
    file.is_file()
        && Entries::in_files(name, [&file.to_path_buf()])
            .is_ok_and(|entries| !entries.keys.is_empty())
}

/// The keys filed under `name` in the files that are read for `now`, where
/// they can all be one machine's: with two keys of one type, as for a pool of
/// servers, they are not. A key filed without its port says nothing about the
/// machine on that port.
pub fn keys_of_one_machine(name: &str, now: &KnownHost) -> Vec<String> {
    let named = KnownHost {
        entry: name.to_string(),
        entry_without_port: None,
        ..now.clone()
    };
    let keys = accepted_keys(&named).unwrap_or_default();
    let types = keys
        .iter()
        .map(|key| &key.key_type)
        .collect::<BTreeSet<_>>();
    if types.len() < keys.len() {
        return Vec::new();
    }
    keys.into_iter().map(|key| key.fingerprint).collect()
}

/// The SHA-256 pins of the keys OpenSSH accepts for `known_host` without
/// asking, or why there are none.
pub fn trusted_fingerprints(known_host: &KnownHost) -> Result<Vec<String>, Untrusted> {
    accepted_keys(known_host).map(|keys| keys.into_iter().map(|key| key.fingerprint).collect())
}

/// The keys OpenSSH accepts for `known_host` without asking, or why there are
/// none.
pub fn trusted_keys(known_host: &KnownHost) -> Result<Vec<HostKey>, Untrusted> {
    accepted_keys(known_host).map(|keys| keys.into_iter().collect())
}

/// Where keys for a Host are filed in one known_hosts file: the name they
/// were found under there, and their lines.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Filed {
    pub file: PathBuf,
    pub name: String,
    pub lines: Vec<usize>,
    /// One of the files the machine's administrator keeps.
    pub global: bool,
    /// Dure's own file of keys a person accepted in Dure.
    pub dure: bool,
}

/// Whether `shown` is marked as revoked for `known_host`, under its name with
/// or without the port, or in its list of revoked keys.
pub(super) fn is_revoked(shown: &ShownKey, known_host: &KnownHost) -> Result<bool, Untrusted> {
    let Some(fingerprint) = &shown.fingerprint else {
        return Ok(shown.revoked);
    };
    if shown.revoked {
        return Ok(true);
    }
    let names = [
        Some(&known_host.entry),
        known_host.entry_without_port.as_ref(),
    ];
    for name in names.into_iter().flatten() {
        let revoked = Entries::of(name, known_host)?.revoked;
        if revoked.iter().any(|key| key.fingerprint == *fingerprint) {
            return Ok(true);
        }
    }
    match (&known_host.revoked_keys, &shown.key) {
        (Some(file), Some(key)) => listed_as_revoked(&BTreeSet::from([HostKey::clone(key)]), file)
            .map(|listed| !listed.is_empty())
            .map_err(Untrusted::Unreadable),
        _ => Ok(false),
    }
}

/// Where the keys for `known_host` are filed under its name, as `ssh-keygen -F`
/// says, Dure's own file last. Keys under the bare host name are not among
/// them: they are the keys of the server on port 22. Nor are lines of a
/// certificate authority or a revoked key.
pub(super) fn filed_at(known_host: &KnownHost) -> Result<Vec<Filed>, Untrusted> {
    let name = known_host.entry.as_str();
    let files = known_host
        .user_files
        .iter()
        .map(|file| (file, false, false))
        .chain(
            known_host
                .global_files
                .iter()
                .map(|file| (file, true, false)),
        )
        .chain(
            known_host
                .accepted_in_dure
                .iter()
                .map(|file| (file, false, true)),
        );
    let mut filed = Vec::new();
    for (file, global, dure) in files {
        if !file.is_file() {
            continue;
        }
        let mut search = Command::new("ssh-keygen");
        search.args(["-F", name, "-f"]).arg(file);
        let found = keygen(search).map_err(Untrusted::Unreadable)?;
        // `# Host <name> found: line <n>`, then `CA` or `REVOKED` for those.
        let lines = found
            .stdout
            .lines()
            .filter_map(|line| line.strip_prefix("# Host "))
            .filter_map(|line| line.rsplit_once(" found: line ").map(|(_, rest)| rest))
            .filter_map(|rest| {
                let mut words = rest.split_whitespace();
                let line = words.next()?.parse().ok()?;
                words.next().is_none().then_some(line)
            })
            .collect::<Vec<usize>>();
        if !lines.is_empty() {
            filed.push(Filed {
                file: file.clone(),
                name: name.to_owned(),
                lines,
                global,
                dure,
            });
        }
    }
    Ok(filed)
}

impl Entries {
    /// What every known_hosts file of the person's read for `known_host` says
    /// about `name`.
    fn of(name: &str, known_host: &KnownHost) -> Result<Self, Untrusted> {
        Self::in_files(
            name,
            known_host.user_files.iter().chain(&known_host.global_files),
        )
    }

    /// What `files` say about `name`.
    fn in_files<'a>(
        name: &str,
        files: impl IntoIterator<Item = &'a PathBuf>,
    ) -> Result<Self, Untrusted> {
        let mut entries = Self::default();
        for file in files {
            if file.is_file() {
                let mut search = Command::new("ssh-keygen");
                search.args(["-F", name, "-f"]).arg(file);
                let found = keygen(search).map_err(Untrusted::Unreadable)?;
                entries.read(&found.stdout);
            }
        }
        Ok(entries)
    }
}

fn keygen(command: Command) -> Result<process::Finished, String> {
    process::run_within(command, KEYGEN_TIMEOUT, MAX_KEYGEN_OUTPUT_BYTES).map_err(|failure| {
        if failure == process::not_found("ssh-keygen") {
            failure
        } else {
            format!("ssh-keygen could not read it ({failure})")
        }
    })
}

/// The `keys` that `RevokedHostKeys` lists. OpenSSH refuses every host while
/// it cannot read that file, and so does this.
fn listed_as_revoked(keys: &BTreeSet<HostKey>, file: &Path) -> Result<Vec<HostKey>, String> {
    let unreadable = |reason: String| {
        format!(
            "the RevokedHostKeys file {} could not be checked: {reason}",
            file.display()
        )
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
    let mut query = Command::new("ssh-keygen");
    query.args(["-Q", "-f"]).arg(list).arg(file.path());
    let output = keygen(query)?;
    if output.status.success() {
        Ok(false)
    } else if output.stdout.contains("REVOKED") {
        Ok(true)
    } else {
        Err(output.stderr)
    }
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
pub fn types_of(pins: &[String], look_up: impl FnOnce()) -> Vec<String> {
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

    /// A key line's type and blob, with `body` for the key material.
    fn key(key_type: &str, body: &str) -> String {
        let mut blob = u32::try_from(key_type.len())
            .unwrap()
            .to_be_bytes()
            .to_vec();
        blob.extend_from_slice(key_type.as_bytes());
        blob.extend_from_slice(body.as_bytes());
        format!("{key_type} {}", STANDARD.encode(blob))
    }

    #[test]
    fn known_hosts_lines_are_told_apart_by_their_marker() {
        let (plain, other) = (key("ssh-ed25519", "plain"), key("ssh-ed25519", "other"));
        let mislabelled = plain.replace("ssh-ed25519 ", "ssh-rsa ");
        let mut entries = Entries::default();
        entries.read(&format!(
            "# Host db.corp found: line 1 CA\n@cert-authority *.corp {other}\n\
             # Host db.corp found: line 2 REVOKED\n@revoked *.corp {other}\n\
             # Host db.corp found: line 3\ndb.corp {plain} a comment\ndb.corp {plain}\n\
             db.corp ssh-ed25519 not*base64\ndb.corp {mislabelled}\n@future db.corp {other}\n"
        ));
        let expected = |line: &str| {
            let (key_type, blob) = line.split_once(' ').unwrap();
            BTreeSet::from([HostKey::new(key_type, blob).unwrap()])
        };
        assert_eq!(
            entries,
            Entries {
                keys: expected(&plain),
                revoked: expected(&other),
                authority: true,
            }
        );
        assert_eq!(
            HostKey::new("ssh-rsa", "AAAAB3NzaC1yc2E=")
                .unwrap()
                .fingerprint,
            "SHA256:zBURJC4mpQ6j/DLIDJakTQANmGP4cn9OftElBH5WBrg"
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
