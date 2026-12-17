//! Keys a person accepted in Dure, and what Dure has said about each name.
//!
//! `<Dure home>/ssh/known_hosts` keeps the keys, in known_hosts form. Every
//! connection's trust reading takes them only where the person's own files
//! hold no key for the name (`hmux_ssh_transport::KnownHost::accepted_in_dure`).
//! Nothing here writes to `~/.ssh`.
//!
//! `<Dure home>/ssh/key-asks.json` keeps the keys a card asks a person about,
//! and the ones they declined ([`asks`]).
//!
//! A key taken back here is also taken out of each backend profile's pinned
//! copy under `<Dure home>/backend-ssh` ([`profile_pins`]), and stays listed
//! in `<Dure home>/ssh/withdrawn-keys.json` until Dure trusts it again
//! ([`withdrawn`]).
//!
//! `<Dure home>/ssh/key-record.json` keeps, for each known_hosts name:
//! - `shown`: the fingerprints Dure printed for it as not trusted;
//! - `trusted`: the keys Dure has trusted for it, from any file;
//! - `changed`: the keys it reported as changed.
//!
//! A fingerprint given on the command line counts only for a name the record
//! has never seen: never checked, connected to, refused or printed on this
//! install. So a removed or replaced key is never followed by one an agent
//! passes. Nor is a fingerprint Dure printed for any name taken. Every
//! connection keeps the keys it trusts and the ones it refused
//! ([`keep_rejected_key`]), as does every check, before anything prints them.
//!
//! One writer at a time, across processes: every change happens under the lock
//! file, after reading both files again, and lands by a rename.
//!
//! The record is seeded once, from the SSH Hosts registered when the app
//! starts, before a window can register one ([`make_record_at_start`]). Their
//! names start seen, as the trust reading names them: earlier releases printed
//! their fingerprints without keeping any. A fresh install starts empty. Until
//! the seed is done (`started`), no fingerprint is taken: a seed that failed,
//! or a registry it could not read, takes none rather than one it should not. The anchor `ssh-trust.created` beside the
//! folder is a tripwire: a record gone while it is there is made again from
//! the Hosts registered then. Deleting Dure's own files is code running as the
//! person rewriting Dure, which this does not defend against.

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

pub(crate) mod asks;
pub(crate) mod listing;
mod profile_pins;
mod withdrawn;
pub(crate) use listing::tell_windows_of_changes;
#[cfg(not(windows))]
pub(crate) use profile_pins::tell_lost_to;

const RECORD_VERSION: u32 = 1;
/// Fingerprints kept per list for one name. One more can't be kept, and so is
/// never printed.
const MAX_PER_LIST: usize = 64;
/// Names kept in all. A name past this can't be kept, so nothing about it is
/// printed.
const MAX_NAMES: usize = 4096;
/// How long the seed may resolve one Host, as a connection would, and all of
/// them. It runs beside the app's start, not before it.
const SEED_HOST_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);
const SEED_LIMIT: std::time::Duration = std::time::Duration::from_secs(60);
/// The largest `agents.json` the app writes.
const MAX_REGISTRY_BYTES: u64 = 16 * 1024 * 1024;
/// The largest record or known_hosts file read back.
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;

/// The key types Dure's SSH clients can verify, which are the only ones kept.
const KEY_TYPES: [&str; 5] = [
    "ssh-ed25519",
    "ecdsa-sha2-nistp256",
    "ecdsa-sha2-nistp384",
    "ecdsa-sha2-nistp521",
    "ssh-rsa",
];

/// Dure's folder of SSH trust.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct DureKeys {
    dir: PathBuf,
}

/// What Dure has said about one known_hosts name.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct NameRecord {
    #[serde(default)]
    pub(super) shown: BTreeSet<String>,
    #[serde(default)]
    pub(super) trusted: BTreeSet<String>,
    #[serde(default)]
    pub(super) changed: BTreeSet<String>,
    /// Written by builds before 2a's last review; never set now.
    #[serde(default, skip_serializing)]
    pub(super) full: bool,
    /// An SSH Host an earlier release left was registered under it.
    #[serde(default)]
    pub(super) seeded: bool,
}

impl NameRecord {
    /// Whether a key has been trusted for the name before, or one was
    /// reported as changed: a new key there replaces one.
    pub(super) fn replaces(&self) -> bool {
        self.full || !self.trusted.is_empty() || !self.changed.is_empty()
    }
}

/// The record of every name.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(super) struct Record {
    #[serde(default = "record_version")]
    version: u32,
    #[serde(default)]
    names: BTreeMap<String, NameRecord>,
    /// The Hosts registered at start are seeded. Until then, no fingerprint is
    /// taken.
    #[serde(default)]
    started: bool,
    /// Written by builds before 2a's last review; never set now.
    #[serde(default, skip_serializing, rename = "full")]
    legacy_full: bool,
}

fn record_version() -> u32 {
    RECORD_VERSION
}

/// What Dure says about a name, to keep.
#[derive(Clone, Copy, Debug)]
pub(super) enum Said<'a> {
    /// These keys are trusted for it.
    Trusted(&'a [String]),
    /// It printed this fingerprint as not trusted.
    Shown(&'a str),
    /// It reported this key as changed, which it also printed.
    Changed(&'a str),
}

impl Record {
    fn new() -> Self {
        Self {
            version: RECORD_VERSION,
            names: BTreeMap::new(),
            started: false,
            legacy_full: false,
        }
    }

    /// Whether the Hosts registered at start are seeded.
    pub(super) fn started(&self) -> bool {
        self.started
    }

    /// Marks `name` seen, as an earlier release's Host's.
    fn seed(&mut self, name: &str) {
        if self.names.contains_key(name) || self.names.len() < MAX_NAMES {
            self.names.entry(name.to_string()).or_default().seeded = true;
        }
    }

    /// Whether the record has seen `name` at all.
    pub(super) fn seen(&self, name: &str) -> bool {
        self.names.contains_key(name)
    }

    /// Whether Dure printed `fingerprint`, for any name: as not trusted, or as
    /// a trusted key a receipt or a profile lookup lists.
    pub(super) fn printed(&self, fingerprint: &str) -> bool {
        self.names.values().any(|record| {
            record.shown.contains(fingerprint)
                || record.changed.contains(fingerprint)
                || record.trusted.contains(fingerprint)
        })
    }

    /// What is known of `name`.
    pub(super) fn of(&self, name: &str) -> NameRecord {
        self.names.get(name).cloned().unwrap_or_default()
    }

    /// Keeps `said` about `name`. Returns whether anything changed. A name
    /// the record has no room for is an error: what can't be kept is never
    /// printed.
    fn keep(&mut self, name: &str, said: Said<'_>) -> Result<bool, String> {
        if !self.names.contains_key(name) && self.names.len() >= MAX_NAMES {
            return Err(format!("Dure's SSH key record has no room for another name than its {MAX_NAMES}"));
        }
        let record = self.names.entry(name.to_string()).or_default();
        let mut add = |list: fn(&mut NameRecord) -> &mut BTreeSet<String>, value: &str| {
            if list(record).contains(value) {
                return Ok(false);
            }
            if list(record).len() >= MAX_PER_LIST {
                return Err(format!(
                    "Dure's SSH key record has no room for another key under {name}"
                ));
            }
            list(record).insert(value.to_string());
            Ok(true)
        };
        Ok(match said {
            Said::Trusted(keys) => {
                let mut changed = false;
                for key in keys {
                    changed |= add(|r| &mut r.trusted, key)?;
                }
                changed
            }
            Said::Shown(key) => add(|r| &mut r.shown, key)?,
            Said::Changed(key) => add(|r| &mut r.shown, key)? | add(|r| &mut r.changed, key)?,
        })
    }
}

/// Held while one process changes Dure's SSH trust.
pub(super) struct Locked<'a> {
    keys: &'a DureKeys,
    _lock: File,
}

/// Pairs already in the record, so a connection reads it once per key.
static REMEMBERED: LazyLock<Mutex<HashSet<(PathBuf, String, String)>>> =
    LazyLock::new(|| Mutex::new(HashSet::new()));

impl DureKeys {
    /// Under the app root: `$DURE_HOME`, else `~/.dure`.
    pub(crate) fn of_user() -> Option<Self> {
        let (root, _) = crate::app_home::app_root_resolution().ok()?;
        Some(Self::at(root.join("ssh")))
    }

    /// The folder `dir`.
    pub(crate) fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// Dure's known_hosts file.
    pub(crate) fn known_hosts(&self) -> PathBuf {
        self.dir.join("known_hosts")
    }

    fn record_path(&self) -> PathBuf {
        self.dir.join("key-record.json")
    }

    /// Beside the folder, so removing the folder leaves it.
    fn anchor_path(&self) -> Option<PathBuf> {
        Some(self.dir.parent()?.join("ssh-trust.created"))
    }

    /// Takes the lock every change happens under.
    pub(super) fn lock(&self) -> Result<Locked<'_>, String> {
        create_owner_dir(&self.dir)?;
        let mut options = OpenOptions::new();
        options.read(true).write(true).create(true);
        owner_only(&mut options);
        let lock = options
            .open(self.dir.join(".lock"))
            .map_err(|error| format!("Dure's SSH trust folder can't be locked: {error}"))?;
        lock.lock_exclusive()
            .map_err(|error| format!("Dure's SSH trust folder can't be locked: {error}"))?;
        let locked = Locked {
            keys: self,
            _lock: lock,
        };
        locked.notice_a_deleted_record()?;
        Ok(locked)
    }

    /// Seeds the record from `hosts`, the SSH Hosts registered when the app
    /// started, once: their names start seen, as `openssh` names them for the
    /// trust reading. Hosts that could not be read leave the record unseeded,
    /// so no fingerprint is taken until a later start reads them.
    pub(crate) fn seed(
        &self,
        hosts: Result<Vec<RegisteredHost>, String>,
        openssh: Option<&hmux_ssh_transport::OpenSsh>,
    ) -> Result<(), String> {
        if self.lock()?.record()?.started {
            return Ok(());
        }
        let names = seed_names(&hosts?, openssh);
        let locked = self.lock()?;
        let mut record = locked.record()?;
        if record.started {
            return Ok(());
        }
        for name in &names {
            record.seed(name);
        }
        record.started = true;
        locked.write_record(&record)
    }

    /// What the app does at start, before a window can register a Host:
    /// every withdrawn key leaves every profile's pinned copy first
    /// ([`Self::sweep_withdrawn`]), then the record is seeded from `hosts`
    /// ([`Self::seed`]), which waits on `ssh -G` for each. A sweep that fails
    /// is logged; the seed's failure is answered.
    fn start(
        &self,
        hosts: Result<Vec<RegisteredHost>, String>,
        openssh: Option<&hmux_ssh_transport::OpenSsh>,
    ) -> Result<(), String> {
        if let Err(failure) = self.sweep_withdrawn() {
            eprintln!("[ssh] withdrawn host keys were not swept out of the backend profiles: {failure}");
        }
        self.seed(hosts, openssh)
    }

    /// [`Self::start`] with the Hosts registered now under this folder's
    /// root, as the app does at start.
    #[cfg(test)]
    pub(crate) fn make_record_at_start(
        &self,
        openssh: Option<&hmux_ssh_transport::OpenSsh>,
    ) -> Result<(), String> {
        self.start(registered_at(self.dir.parent()), openssh)
    }

    /// Keeps `said` about `name`. A connection says what it trusts on every
    /// dial, so pairs this process kept already are not read again.
    pub(super) fn remember(&self, name: &str, said: Said<'_>) -> Result<(), String> {
        if let Said::Trusted(keys) = said {
            let remembered = REMEMBERED.lock().unwrap_or_else(PoisonError::into_inner);
            let pair = |key: &String| (self.dir.clone(), name.to_string(), key.clone());
            if keys.iter().all(|key| remembered.contains(&pair(key))) {
                return Ok(());
            }
        }
        let locked = self.lock()?;
        let mut record = locked.record()?;
        if record.keep(name, said)? {
            locked.write_record(&record)?;
        }
        if let Said::Trusted(keys) = said {
            let mut remembered = REMEMBERED.lock().unwrap_or_else(PoisonError::into_inner);
            for key in keys {
                remembered.insert((self.dir.clone(), name.to_string(), key.clone()));
            }
        }
        Ok(())
    }
}

impl Locked<'_> {
    /// A record gone while the anchor beside the folder says one was made: it
    /// is made again from the Hosts registered now, so their names stay seen.
    fn notice_a_deleted_record(&self) -> Result<(), String> {
        let anchored = self.keys.anchor_path().is_some_and(|anchor| anchor.exists());
        if anchored && !self.keys.record_path().exists() {
            eprintln!("[ssh] Dure's SSH key record was deleted; it is made again from the registered Hosts");
            let mut record = Record::new();
            if let Ok(hosts) = registered_at(self.keys.dir.parent()) {
                for name in seed_names(&hosts, None) {
                    record.seed(&name);
                }
                record.started = true;
            }
            self.write_record(&record)?;
        }
        Ok(())
    }

    /// The record as it is on disk now. A record that can't be read is an
    /// error, never an empty one: an empty one would take any fingerprint.
    pub(super) fn record(&self) -> Result<Record, String> {
        let Some(bytes) = read_bounded(&self.keys.record_path())? else {
            return Ok(Record::new());
        };
        let record: Record = serde_json::from_slice(&bytes)
            .map_err(|error| format!("Dure's SSH key record can't be read: {error}"))?;
        if record.version != RECORD_VERSION {
            return Err(format!(
                "Dure's SSH key record is version {}, which this app does not read",
                record.version
            ));
        }
        Ok(record)
    }

    /// Keeps `said` about `name` in `record` and on disk.
    pub(super) fn keep(&self, record: &mut Record, name: &str, said: Said<'_>) -> Result<(), String> {
        if record.keep(name, said)? {
            self.write_record(record)?;
        }
        Ok(())
    }

    /// Writes `record`, and the anchor beside the folder once.
    fn write_record(&self, record: &Record) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(record)
            .map_err(|error| format!("Dure's SSH key record can't be written: {error}"))?;
        replace(&self.keys.dir, &self.keys.record_path(), &json)?;
        if let Some(anchor) = self.keys.anchor_path().filter(|anchor| !anchor.exists()) {
            let parent = anchor.parent().unwrap_or(&self.keys.dir);
            replace(parent, &anchor, b"Dure keeps a record of SSH host keys in ssh/.\n")?;
        }
        Ok(())
    }

    /// Adds `line` to Dure's known_hosts, after what the file holds now, and
    /// returns what it held. A line someone removed meanwhile stays removed.
    /// A withdrawn key trusted again is swept out of every copy that took it
    /// meanwhile first, and leaves the list of them once its line stands.
    pub(super) fn add_line(&self, line: &AcceptedLine) -> Result<Vec<u8>, String> {
        let fingerprint = BTreeSet::from([line.fingerprint.clone()]);
        let again = self.sweep_before_trusting(&fingerprint)?;
        let path = self.keys.known_hosts();
        let before = read_bounded(&path)?.unwrap_or_default();
        let mut bytes = before.clone();
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(line.text.as_bytes());
        bytes.push(b'\n');
        replace(&self.keys.dir, &path, &bytes)?;
        listing::changed(&self.keys.dir);
        // Still listed, it leaves the list at the next start, where Dure's own
        // known_hosts trusts it.
        if let Err(failure) = self.unlist(&again) {
            eprintln!("[ssh] a host key trusted again stays listed as withdrawn: {failure}");
        }
        Ok(before)
    }

    /// Puts back what Dure's known_hosts held before [`Self::add_line`].
    pub(super) fn restore(&self, before: &[u8]) -> Result<(), String> {
        replace(&self.keys.dir, &self.keys.known_hosts(), before)?;
        listing::changed(&self.keys.dir);
        Ok(())
    }

    /// Takes every line filed under exactly `name` out of Dure's known_hosts:
    /// the person's own files stand in for it now, and it must never fill a
    /// gap again. Answers whether a line went.
    pub(super) fn retire(&self, name: &str) -> Result<bool, String> {
        let path = self.keys.known_hosts();
        let Some(bytes) = read_bounded(&path)? else {
            return Ok(false);
        };
        let text = String::from_utf8_lossy(&bytes);
        let (gone, kept): (Vec<&str>, Vec<&str>) = text
            .lines()
            .partition(|line| line.split_whitespace().next() == Some(name));
        if gone.is_empty() {
            return Ok(false);
        }
        let kept = kept.iter().map(|line| format!("{line}\n")).collect::<String>();
        replace(&self.keys.dir, &path, kept.as_bytes())?;
        listing::changed(&self.keys.dir);
        Ok(true)
    }
}

/// The SSH Hosts registered in any channel under `root`: `<root>/agents.json`
/// and `<root>/channels/*/agents.json`. A registry there that can't be read
/// is an error, never an empty list.
pub(crate) fn registered_at(root: Option<&Path>) -> Result<Vec<RegisteredHost>, String> {
    let Some(root) = root else {
        return Ok(Vec::new());
    };
    let mut registries = vec![root.join("agents.json")];
    if let Ok(channels) = std::fs::read_dir(root.join("channels")) {
        registries.extend(channels.flatten().map(|channel| channel.path().join("agents.json")));
    }
    let mut hosts = Vec::new();
    for registry in registries {
        match read_up_to(&registry, MAX_REGISTRY_BYTES)? {
            None => {}
            Some(bytes) => hosts.extend(registered_hosts(&bytes).ok_or_else(|| {
                format!("the SSH Hosts in {} could not be read", registry.display())
            })?),
        }
    }
    Ok(hosts)
}

/// The names `hosts` start seen under: those saved with each Host, and, with
/// `openssh`, the name the trust reading looks its key up under now (`ssh -G`:
/// `HostKeyAlias`, `HostName`, `Port`), within a bound.
fn seed_names(hosts: &[RegisteredHost], openssh: Option<&hmux_ssh_transport::OpenSsh>) -> Vec<String> {
    let deadline = std::time::Instant::now() + SEED_LIMIT;
    let mut names = Vec::new();
    for host in hosts {
        names.extend(host.saved_names());
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        if let (Some(openssh), false) = (openssh, left.is_zero()) {
            names.extend(host.name_in(openssh, left.min(SEED_HOST_LIMIT)));
        }
    }
    names
}

/// An SSH Host as `agents.json` lists it.
pub(crate) struct RegisteredHost {
    host: String,
    port: u16,
    user: String,
    alias: Option<String>,
    known_as: Option<String>,
    sends_password: bool,
}

impl RegisteredHost {
    /// The names saved with it: an alias's key name, and the address's own.
    fn saved_names(&self) -> Vec<String> {
        let address = self.host.to_ascii_lowercase();
        let own = if self.port == 22 { address } else { format!("[{address}]:{}", self.port) };
        self.known_as.iter().cloned().chain([own]).collect()
    }

    /// The name the trust reading looks its key up under now.
    fn name_in(&self, openssh: &hmux_ssh_transport::OpenSsh, limit: std::time::Duration) -> Option<String> {
        let endpoint = hmux_ssh_transport::SshEndpoint {
            host: self.host.clone(),
            port: self.port,
        };
        let saved = hmux_ssh_transport::SavedHost {
            endpoint: &endpoint,
            user: &self.user,
            // Only the name is looked for here, which no route changes.
            reached: hmux_ssh_transport::SavedAlias {
                known_as: self.known_as.as_deref(),
                route_digest: None,
            },
            sends_password: self.sends_password,
        };
        let (_, known_host) = openssh.locate(saved, self.alias.as_deref(), limit).ok()?;
        Some(known_host.entry)
    }
}

/// The SSH Hosts an `agents.json` registry lists, `None` for one that isn't
/// JSON.
fn registered_hosts(bytes: &[u8]) -> Option<Vec<RegisteredHost>> {
    let registry = serde_json::from_slice::<serde_json::Value>(bytes).ok()?;
    let text = |host: &serde_json::Value, field: &str| {
        host.get(field).and_then(serde_json::Value::as_str).map(str::to_string)
    };
    registry
        .get("sshHosts")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|host| {
            Some(RegisteredHost {
                host: text(host, "host")?,
                port: host
                    .get("port")
                    .and_then(serde_json::Value::as_u64)
                    .and_then(|port| u16::try_from(port).ok())
                    .unwrap_or(22),
                user: text(host, "user").unwrap_or_default(),
                alias: text(host, "sshConfigAlias"),
                known_as: text(host, "knownHostsName"),
                sends_password: text(host, "auth").as_deref() == Some("password"),
            })
        })
        .collect::<Vec<_>>()
        .into()
}

/// At app start, before a window can register a Host: reads the SSH Hosts
/// registered now, then seeds Dure's record of SSH host keys from them beside
/// the start, as the person's own `ssh` names them ([`DureKeys::seed`]). A
/// failure is logged, and no fingerprint is taken until a later start seeds it.
/// Every withdrawn key is swept out of every profile's pinned copy first
/// ([`DureKeys::start`]).
pub(crate) fn make_record_at_start() {
    let Some(keys) = DureKeys::of_user() else {
        return;
    };
    let hosts = registered_at(keys.dir.parent());
    let seeding = std::thread::Builder::new()
        .name("dure-ssh-key-seed".into())
        .spawn(move || {
            let openssh = hmux_ssh_transport::OpenSsh::of_user();
            if let Err(failure) = keys.start(hosts, Some(&openssh)) {
                eprintln!("[ssh] Dure's SSH key record was not seeded: {failure}");
            }
        });
    if let Err(failure) = seeding {
        eprintln!("[ssh] Dure's SSH key record was not seeded: {failure}");
    }
}

/// Keeps a key a connection refused as a changed one for `name`: it differed
/// from the keys that connection trusted. The record is the one beside
/// `accepted_keys`, the Dure file the connection read, so a lab or test home
/// keeps its own. Answers whether it was kept; a refusal prints only a
/// fingerprint that was.
pub(crate) fn keep_rejected_key(accepted_keys: &Path, name: &str, fingerprint: &str) -> bool {
    let Some(dir) = accepted_keys.parent() else {
        return false;
    };
    match DureKeys::at(dir).remember(name, Said::Changed(fingerprint)) {
        Ok(()) => true,
        Err(failure) => {
            eprintln!("[ssh] a refused host key was not kept, so it is not printed: {failure}");
            false
        }
    }
}

/// A line of Dure's known_hosts, built from checked parts only.
#[derive(Debug, PartialEq)]
pub(super) struct AcceptedLine {
    text: String,
    fingerprint: String,
}

/// How a key came to be accepted.
#[derive(Clone, Copy, Debug)]
pub(super) enum Via {
    /// A fingerprint given on the command line that the server's key matched.
    Fingerprint,
    /// A person accepted it on the app's card.
    App,
    /// A person accepted it on their own paired phone.
    Phone,
}

impl Via {
    fn word(self) -> &'static str {
        match self {
            Self::Fingerprint => "fingerprint",
            Self::App => "app",
            Self::Phone => "phone",
        }
    }
}

impl AcceptedLine {
    /// The line that trusts the key `key_type`/`blob` under `name`, which must
    /// have the fingerprint `fingerprint` once written. Refused where a part
    /// could say more than that: a name with a pattern, a comma, a marker or a
    /// space, a key type Dure's SSH clients can't verify, a key that isn't
    /// the one given, or no registered Host's ID to file it for.
    pub(super) fn new(
        name: &str,
        key_type: &str,
        blob: &str,
        fingerprint: &str,
        via: Via,
        at: &str,
        host_id: &str,
    ) -> Result<Self, String> {
        writable_name(name)?;
        // A key belongs to the Host it was accepted for, whose row shows it
        // and whose removal takes it out.
        if !valid_host_id(host_id) {
            return Err("a key is accepted only for an SSH Host Dure has registered".to_string());
        }
        if !KEY_TYPES.contains(&key_type) {
            return Err(format!("Dure can't verify a {key_type} host key"));
        }
        // Encoded again from its bytes, so the line holds only base64.
        use base64::Engine as _;
        let engine = base64::engine::general_purpose::STANDARD;
        let wire = engine
            .decode(blob)
            .map_err(|_| "the host key is not base64".to_string())?;
        let key = hmux_ssh_transport::HostKey::from_wire(&wire)
            .filter(|key| key.key_type == key_type)
            .ok_or_else(|| "the host key is not of the type it claims".to_string())?;
        if key.fingerprint != fingerprint {
            return Err("the host key is not the one that was matched".to_string());
        }
        let at = at
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, ':' | '-' | '.'))
            .then_some(at)
            .ok_or_else(|| "the time can't be written".to_string())?;
        let text = format!(
            "{name} {key_type} {} accepted-in-dure via={} at={at} host={host_id}",
            engine.encode(&wire),
            via.word()
        );
        Ok(Self {
            text,
            fingerprint: key.fingerprint,
        })
    }
}

/// Refuses a known_hosts name whose line could trust more than that name: a
/// pattern (`*`, `?`, `!`), a list (`,`), a marker (`@`), a hashed name (`|`),
/// a comment (`#`), or a space that would end the name early.
pub(super) fn writable_name(name: &str) -> Result<(), String> {
    let plain = |part: &str| {
        !part.is_empty()
            && part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'))
    };
    let bracketed = name
        .strip_prefix('[')
        .and_then(|rest| rest.split_once("]:"))
        .is_some_and(|(host, port)| {
            plain(host) && !port.is_empty() && port.chars().all(|c| c.is_ascii_digit())
        });
    if name.len() <= 255 && (bracketed || plain(name)) {
        Ok(())
    } else {
        Err(format!(
            "{} can't be written to Dure's known_hosts as it is",
            name.escape_default()
        ))
    }
}

/// `SHA256:` and 43 characters of unpadded base64, as `ssh-keygen -l` prints.
pub(crate) fn is_sha256_fingerprint(text: &str) -> bool {
    text.strip_prefix("SHA256:").is_some_and(|digest| {
        digest.len() == 43
            && digest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '+' || c == '/')
    })
}

/// A Host ID as the app makes them. One registered from an SSH config alias
/// carries the alias in hex, and aliases run to 512 bytes.
pub(crate) fn valid_host_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 2048
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The file's bytes, `None` where it does not exist.
fn read_bounded(path: &Path) -> Result<Option<Vec<u8>>, String> {
    read_up_to(path, MAX_FILE_BYTES)
}

/// The file's bytes up to `limit`, `None` where it does not exist.
fn read_up_to(path: &Path, limit: u64) -> Result<Option<Vec<u8>>, String> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{} can't be read: {error}", path.display())),
    };
    let size = file
        .metadata()
        .map_err(|error| format!("{} can't be read: {error}", path.display()))?
        .len();
    if size > limit {
        return Err(format!("{} is larger than Dure reads", path.display()));
    }
    let mut bytes = Vec::new();
    use std::io::Read as _;
    file.take(limit + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{} can't be read: {error}", path.display()))?;
    Ok(Some(bytes))
}

/// Puts `bytes` at `path` by a rename, owner-only.
fn replace(dir: &Path, path: &Path, bytes: &[u8]) -> Result<(), String> {
    replace_unless(dir, path, bytes, || false).map(|_| ())
}

/// [`replace`], unless `changed` says, just before the rename, that `path`
/// no longer holds what was read: for a file another process replaces
/// without Dure's lock. Answers whether it was replaced.
fn replace_unless(
    dir: &Path,
    path: &Path,
    bytes: &[u8],
    changed: impl FnOnce() -> bool,
) -> Result<bool, String> {
    let failed = |error: std::io::Error| format!("{} can't be written: {error}", path.display());
    let mut file = tempfile::Builder::new()
        .prefix(".write-")
        .tempfile_in(dir)
        .map_err(failed)?;
    file.write_all(bytes).map_err(failed)?;
    file.as_file().sync_all().map_err(failed)?;
    if changed() {
        return Ok(false);
    }
    file.persist(path).map_err(|error| failed(error.error))?;
    // What was looked up in the file before is read again.
    hmux_ssh_transport::forget_known_host_lookups();
    Ok(true)
}

/// Makes Dure's SSH trust folder, owner-only. Answers whether it was made now.
fn create_owner_dir(dir: &Path) -> Result<bool, String> {
    let failed = |error: std::io::Error| {
        format!("Dure's SSH trust folder {} can't be made: {error}", dir.display())
    };
    match std::fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.is_dir() => return Ok(false),
        Ok(_) => {
            return Err(format!(
                "Dure's SSH trust folder {} is not a folder",
                dir.display()
            ))
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(failed(error)),
    }
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        builder.mode(0o700);
    }
    builder.create(dir).map_err(failed)?;
    Ok(true)
}

#[cfg(unix)]
fn owner_only(options: &mut OpenOptions) {
    use std::os::unix::fs::OpenOptionsExt;
    options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
}

#[cfg(not(unix))]
fn owner_only(_options: &mut OpenOptions) {}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine as _;
    use sha2::Digest as _;

    /// A host key's known_hosts blob and fingerprint.
    pub(super) fn key(body: &[u8]) -> (String, String) {
        let mut wire = 11_u32.to_be_bytes().to_vec();
        wire.extend_from_slice(b"ssh-ed25519");
        wire.extend_from_slice(body);
        let blob = base64::engine::general_purpose::STANDARD.encode(&wire);
        let digest = sha2::Sha256::digest(&wire);
        let fingerprint = format!(
            "SHA256:{}",
            base64::engine::general_purpose::STANDARD_NO_PAD.encode(digest)
        );
        (blob, fingerprint)
    }

    #[test]
    fn a_name_that_could_trust_more_than_itself_is_refused() {
        for name in ["db.example", "[db.example]:2222", "[::1]:22", "vm-trust_1", "10.0.0.5"] {
            assert!(writable_name(name).is_ok(), "{name}");
        }
        for name in [
            "",
            "db,evil",
            "*.example",
            "db?",
            "!db",
            "@cert-authority",
            "|1|salt|hash",
            "#db",
            "db example",
            "db\n@revoked",
            "[db.example]",
            "[db.example]:",
            "[db.example]:22x",
            "[*]:22",
            "db\u{e9}",
        ] {
            assert!(writable_name(name).is_err(), "{name:?}");
        }
    }

    #[test]
    fn a_line_holds_only_the_matched_key() {
        let (blob, fingerprint) = key(b"server");
        let line = AcceptedLine::new(
            "[db.example]:2222",
            "ssh-ed25519",
            &blob,
            &fingerprint,
            Via::Fingerprint,
            "2026-12-14T10:00:00Z",
            "host-1",
        )
        .unwrap();
        assert_eq!(
            line.text,
            format!(
                "[db.example]:2222 ssh-ed25519 {blob} accepted-in-dure via=fingerprint \
                 at=2026-12-14T10:00:00Z host=host-1"
            )
        );
        let (_, other) = key(b"other");
        let refused = |name: &str, key_type: &str, blob: &str, fingerprint: &str| {
            AcceptedLine::new(name, key_type, blob, fingerprint, Via::Fingerprint, "t", "host-1")
                .is_err()
        };
        assert!(refused("db,evil", "ssh-ed25519", &blob, &fingerprint));
        assert!(refused("db", "ssh-dss", &blob, &fingerprint));
        assert!(refused("db", "ssh-rsa", &blob, &fingerprint));
        assert!(refused("db", "ssh-ed25519", &blob, &other));
        assert!(refused("db", "ssh-ed25519", "not base64!", &fingerprint));
        // A key belongs to a registered Host: none, or an ID that isn't one,
        // is refused rather than written.
        let from_a_long_alias = format!("host-ssh-config-{}", "61".repeat(512));
        assert!(
            AcceptedLine::new("db", "ssh-ed25519", &blob, &fingerprint, Via::Fingerprint, "t", &from_a_long_alias)
                .is_ok()
        );
        for host_id in ["", "a b", "host=2"] {
            assert!(
                AcceptedLine::new("db", "ssh-ed25519", &blob, &fingerprint, Via::Fingerprint, "t", host_id)
                    .is_err(),
                "{host_id:?}"
            );
        }
    }

    #[test]
    fn only_sha256_fingerprints_as_ssh_keygen_prints_them_are_taken() {
        let (_, fingerprint) = key(b"server");
        assert!(is_sha256_fingerprint(&fingerprint));
        for text in [
            "",
            "SHA256:",
            "MD5:12:34",
            &format!("{fingerprint}="),
            &fingerprint.replace("SHA256:", "sha256:"),
            &format!("{fingerprint} "),
        ] {
            assert!(!is_sha256_fingerprint(text), "{text:?}");
        }
    }

    #[test]
    fn what_dure_said_about_a_name_is_kept_until_it_is_full() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        keys.remember("db", Said::Shown("SHA256:a")).unwrap();
        keys.remember("db", Said::Changed("SHA256:b")).unwrap();
        keys.remember("db", Said::Trusted(&["SHA256:c".to_string()])).unwrap();
        let record = keys.lock().unwrap().record().unwrap();
        assert_eq!(
            record.of("db"),
            NameRecord {
                shown: BTreeSet::from(["SHA256:a".into(), "SHA256:b".into()]),
                trusted: BTreeSet::from(["SHA256:c".into()]),
                changed: BTreeSet::from(["SHA256:b".into()]),
                full: false,
                seeded: false,
            }
        );
        assert!(record.of("db").replaces() && record.seen("db"));
        assert!(!record.seen("other") && !record.of("other").replaces());

        // A key one list has no room for is never kept, and so never printed.
        let mut full = Record::new();
        for index in 0..MAX_PER_LIST {
            full.keep("db", Said::Shown(&format!("SHA256:{index}"))).unwrap();
        }
        assert!(full.keep("db", Said::Shown("SHA256:one-more")).is_err());
        assert!(full.keep("db", Said::Changed("SHA256:one-more")).is_err());
        assert!(!full.printed("SHA256:one-more"));
        // Another name than the record has room for is never kept, and so
        // never printed; the names it holds stay as they were.
        let mut many = Record::new();
        for index in 0..MAX_NAMES {
            many.keep(&format!("db{index}"), Said::Shown("SHA256:a")).unwrap();
        }
        assert!(many.keep("one-more", Said::Shown("SHA256:b")).is_err());
        assert!(!many.seen("one-more") && !many.of("db1").replaces());
    }

    #[test]
    fn a_record_that_cant_be_read_is_never_taken_for_an_empty_one() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        keys.remember("db", Said::Shown("SHA256:a")).unwrap();
        std::fs::write(keys.record_path(), b"{not json").unwrap();
        assert!(keys.lock().unwrap().record().is_err());
        assert!(keys.remember("db", Said::Shown("SHA256:b")).is_err());
    }

    #[test]
    fn a_fingerprint_printed_for_any_name_counts_as_printed() {
        let mut record = Record::new();
        record.keep("db.example", Said::Shown("SHA256:a")).unwrap();
        record.keep("db.example", Said::Changed("SHA256:b")).unwrap();
        record.keep("db.example", Said::Trusted(&["SHA256:t".to_string()])).unwrap();
        assert!(record.printed("SHA256:a") && record.printed("SHA256:b"));
        // A trusted key a receipt or profile lookup listed counts as printed.
        assert!(record.printed("SHA256:t"));
        assert!(!record.printed("SHA256:c"));
        // Under another name of the same server, too.
        assert!(!record.seen("10.0.0.5") && record.printed("SHA256:a"));
    }

    fn registries(dir: &Path) {
        std::fs::create_dir_all(dir.join("channels/dev")).unwrap();
        std::fs::write(
            dir.join("agents.json"),
            r#"{"version":3,"sshHosts":[{"host":"DB.example","port":22,"knownHostsName":null},
                {"host":"10.0.0.5","port":2222,"knownHostsName":"vm-trust"}]}"#,
        )
        .unwrap();
        std::fs::write(
            dir.join("channels/dev/agents.json"),
            r#"{"version":3,"sshHosts":[{"host":"dev.example","port":22}]}"#,
        )
        .unwrap();
    }

    #[test]
    fn the_record_made_at_start_has_seen_every_registered_host() {
        let dir = tempfile::tempdir().unwrap();
        registries(dir.path());
        let keys = DureKeys::at(dir.path().join("ssh"));
        assert!(!keys.lock().unwrap().record().unwrap().started());
        keys.make_record_at_start(None).unwrap();
        let record = keys.lock().unwrap().record().unwrap();
        assert!(record.started());
        for name in ["db.example", "[10.0.0.5]:2222", "vm-trust", "dev.example"] {
            assert!(record.seen(name) && record.of(name).seeded, "{name}");
            assert!(!record.of(name).replaces(), "{name}");
        }
        // A name first seen later is not, and nothing else is printed.
        assert!(!record.seen("new.example") && !record.printed("SHA256:anything"));
        assert!(dir.path().join("ssh-trust.created").exists());

        // Made once: a Host registered afterwards is not seeded at the next
        // start.
        std::fs::write(
            dir.path().join("agents.json"),
            r#"{"version":3,"sshHosts":[{"host":"new.example","port":22}]}"#,
        )
        .unwrap();
        keys.make_record_at_start(None).unwrap();
        assert!(!keys.lock().unwrap().record().unwrap().seen("new.example"));

        // A fresh install starts empty.
        let fresh = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(fresh.path().join("ssh"));
        keys.make_record_at_start(None).unwrap();
        let record = keys.lock().unwrap().record().unwrap();
        assert!(record.started() && !record.seen("db.example"));

        // A registry that can't be read leaves the record unstarted, so no
        // fingerprint is taken until a later start reads it; one the app could
        // have written, up to 16 MiB, is read.
        let unreadable = tempfile::tempdir().unwrap();
        std::fs::write(unreadable.path().join("agents.json"), b"{not json").unwrap();
        let keys = DureKeys::at(unreadable.path().join("ssh"));
        assert!(keys.make_record_at_start(None).is_err());
        assert!(!keys.lock().unwrap().record().unwrap().started());
        let large = tempfile::tempdir().unwrap();
        let padding = "x".repeat(5 * 1024 * 1024);
        std::fs::write(
            large.path().join("agents.json"),
            format!(r#"{{"padding":"{padding}","sshHosts":[{{"host":"big.example","port":22}}]}}"#),
        )
        .unwrap();
        let keys = DureKeys::at(large.path().join("ssh"));
        keys.make_record_at_start(None).unwrap();
        assert!(keys.lock().unwrap().record().unwrap().seen("big.example"));
    }

    #[test]
    fn a_record_deleted_under_the_anchor_is_made_again_from_the_registered_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        keys.make_record_at_start(None).unwrap();
        registries(dir.path());
        std::fs::remove_file(keys.record_path()).unwrap();
        let record = keys.lock().unwrap().record().unwrap();
        assert!(record.started() && record.seen("db.example"));

        std::fs::remove_dir_all(dir.path().join("ssh")).unwrap();
        assert!(keys.lock().unwrap().record().unwrap().seen("dev.example"));
    }

    #[test]
    fn a_record_an_earlier_build_of_this_change_wrote_is_still_read() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        keys.make_record_at_start(None).unwrap();
        std::fs::write(
            keys.record_path(),
            r#"{"version":1,"full":false,"names":{"db":{"shown":["SHA256:a"],"full":false}}}"#,
        )
        .unwrap();
        let record = keys.lock().unwrap().record().unwrap();
        assert!(record.seen("db") && !record.started());
    }

    #[test]
    fn a_retired_name_leaves_every_other_line() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let locked = keys.lock().unwrap();
        for (name, body) in [("db", &b"one"[..]), ("db.example", b"two"), ("db", b"three")] {
            let (blob, fingerprint) = key(body);
            let line = AcceptedLine::new(name, "ssh-ed25519", &blob, &fingerprint, Via::Fingerprint, "t", "host-1")
                .unwrap();
            locked.add_line(&line).unwrap();
        }
        assert!(locked.retire("db").unwrap());
        let text = std::fs::read_to_string(keys.known_hosts()).unwrap();
        assert_eq!(text.lines().count(), 1, "{text}");
        assert!(text.starts_with("db.example "), "{text}");
        assert!(!locked.retire("db").unwrap());
    }

    #[test]
    fn two_writers_at_once_keep_every_line() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let writers = (0..8)
            .map(|index| {
                let keys = keys.clone();
                std::thread::spawn(move || {
                    let (blob, fingerprint) = key(format!("server-{index}").as_bytes());
                    let line = AcceptedLine::new(
                        &format!("db{index}"),
                        "ssh-ed25519",
                        &blob,
                        &fingerprint,
                        Via::Fingerprint,
                        "t",
                        "host-1",
                    )
                    .unwrap();
                    keys.lock().unwrap().add_line(&line).unwrap();
                    keys.remember(&format!("db{index}"), Said::Trusted(&[fingerprint])).unwrap();
                })
            })
            .collect::<Vec<_>>();
        for writer in writers {
            writer.join().unwrap();
        }
        let text = std::fs::read_to_string(keys.known_hosts()).unwrap();
        let record = keys.lock().unwrap().record().unwrap();
        for index in 0..8 {
            assert!(text.contains(&format!("db{index} ssh-ed25519 ")), "{text}");
            assert!(record.of(&format!("db{index}")).replaces());
        }
        assert_eq!(text.lines().count(), 8);
    }

    #[test]
    fn a_line_is_added_after_what_the_file_holds_now() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let (first, first_fingerprint) = key(b"first");
        let (second, second_fingerprint) = key(b"second");
        let line = |blob: &str, fingerprint: &str| {
            AcceptedLine::new("db", "ssh-ed25519", blob, fingerprint, Via::Fingerprint, "t", "host-1")
                .unwrap()
        };
        keys.lock().unwrap().add_line(&line(&first, &first_fingerprint)).unwrap();
        // Removed by hand meanwhile, as `ssh-keygen -R` would.
        std::fs::write(keys.known_hosts(), "").unwrap();
        let locked = keys.lock().unwrap();
        let before = locked.add_line(&line(&second, &second_fingerprint)).unwrap();
        let text = std::fs::read_to_string(keys.known_hosts()).unwrap();
        assert!(!text.contains(&first) && text.contains(&second), "{text}");
        // A line that does not read back is taken out again.
        locked.restore(&before).unwrap();
        assert_eq!(std::fs::read_to_string(keys.known_hosts()).unwrap(), "");
        drop(locked);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode(&keys.known_hosts()), 0o600);
            assert_eq!(mode(&keys.dir), 0o700);
        }
    }
}
