//! Keys a person accepted in Dure, and what Dure has said about each name.
//!
//! `<Dure home>/ssh/known_hosts` keeps the keys, in known_hosts form. Every
//! connection's trust reading takes them only where the person's own files
//! hold no key for the name (`hmux_ssh_transport::KnownHost::accepted_in_dure`).
//! Nothing here writes to `~/.ssh`.
//!
//! `<Dure home>/ssh/key-record.json` keeps, for each known_hosts name:
//! - `shown`: the fingerprints Dure printed for it as not trusted;
//! - `trusted`: the keys Dure has trusted for it, from any file;
//! - `changed`: the keys it reported as changed.
//!
//! A fingerprint given on the command line counts only for a first key: never
//! where the name has a `trusted` or `changed` record, so a removed or replaced
//! key is never followed by one an agent passes, and never one Dure printed,
//! for any name, before it was given. Every connection keeps the keys it
//! trusts and the ones it refused ([`remember_rejected`]), as does every check.
//!
//! One writer at a time, across processes: every change happens under the lock
//! file, after reading both files again, and lands by a rename.
//!
//! The record is made with its folder. Every SSH Host registered then, in any
//! channel's `agents.json`, starts full: earlier releases printed fingerprints
//! for them without keeping any. A record gone after that, or a folder gone
//! while the anchor beside it (`ssh-trust.created`) is there, comes back full,
//! so deleting it takes no fingerprint more.

use fs2::FileExt;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fs::{File, OpenOptions};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

const RECORD_VERSION: u32 = 1;
/// Fingerprints kept per list for one name. A list that would grow past this
/// marks the name full, and a full name takes no fingerprint from the command
/// line again.
const MAX_PER_LIST: usize = 64;
/// Names kept in all. Past this the whole record is full.
const MAX_NAMES: usize = 4096;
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
    /// A list outgrew [`MAX_PER_LIST`].
    #[serde(default)]
    pub(super) full: bool,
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
    version: u32,
    #[serde(default)]
    names: BTreeMap<String, NameRecord>,
    /// More names than [`MAX_NAMES`] were to be kept.
    #[serde(default)]
    full: bool,
}

impl Default for Record {
    fn default() -> Self {
        Self {
            version: RECORD_VERSION,
            names: BTreeMap::new(),
            full: false,
        }
    }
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
    /// Marks `name` full: no fingerprint is taken for it again.
    fn mark_full(&mut self, name: &str) {
        if !self.names.contains_key(name) && self.names.len() >= MAX_NAMES {
            self.full = true;
            return;
        }
        self.names.entry(name.to_string()).or_default().full = true;
    }

    /// Whether Dure printed `fingerprint` as not trusted, for any name. A full
    /// record may have dropped it, so it answers yes.
    pub(super) fn printed(&self, fingerprint: &str) -> bool {
        self.full
            || self.names.values().any(|record| {
                record.full
                    || record.shown.contains(fingerprint)
                    || record.changed.contains(fingerprint)
            })
    }

    /// What is known of `name`. A full record answers as a full name.
    pub(super) fn of(&self, name: &str) -> NameRecord {
        let mut record = self.names.get(name).cloned().unwrap_or_default();
        record.full |= self.full;
        record
    }

    /// Keeps `said` about `name`. Returns whether anything changed.
    fn keep(&mut self, name: &str, said: Said<'_>) -> bool {
        if !self.names.contains_key(name) && self.names.len() >= MAX_NAMES {
            let changed = !self.full;
            self.full = true;
            return changed;
        }
        let record = self.names.entry(name.to_string()).or_default();
        let mut add = |list: fn(&mut NameRecord) -> &mut BTreeSet<String>, value: &str| {
            if list(record).contains(value) {
                return false;
            }
            if list(record).len() >= MAX_PER_LIST {
                let changed = !record.full;
                record.full = true;
                return changed;
            }
            list(record).insert(value.to_string());
            true
        };
        match said {
            Said::Trusted(keys) => keys
                .iter()
                .fold(false, |changed, key| add(|r| &mut r.trusted, key) | changed),
            Said::Shown(key) => add(|r| &mut r.shown, key),
            Said::Changed(key) => add(|r| &mut r.shown, key) | add(|r| &mut r.changed, key),
        }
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
        let made = create_owner_dir(&self.dir)?;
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
        locked.make_record(made)?;
        Ok(locked)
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
        if record.keep(name, said) {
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
    /// Makes the record where there is none. Made with the folder `made` and no
    /// anchor, it is a first record: the names of every SSH Host registered now
    /// start full. Otherwise one was there and is gone, so all of it is full.
    fn make_record(&self, made: bool) -> Result<(), String> {
        let anchor = self.keys.anchor_path();
        let anchored = anchor.as_ref().is_some_and(|anchor| anchor.exists());
        if !self.keys.record_path().exists() {
            let record = if made && !anchored {
                seeded(self.keys.dir.parent())
            } else {
                Record {
                    full: true,
                    ..Record::default()
                }
            };
            self.write_record(&record)?;
        }
        if let (Some(anchor), false) = (anchor, anchored) {
            let parent = anchor.parent().unwrap_or(&self.keys.dir);
            replace(parent, &anchor, b"Dure keeps a record of SSH host keys in ssh/.\n")?;
        }
        Ok(())
    }

    /// The record as it is on disk now. A record that can't be read is an
    /// error, never an empty one: an empty one would take any fingerprint. One
    /// gone answers as full for the same reason.
    pub(super) fn record(&self) -> Result<Record, String> {
        let Some(bytes) = read_bounded(&self.keys.record_path())? else {
            return Ok(Record {
                full: true,
                ..Record::default()
            });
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
        if record.keep(name, said) {
            self.write_record(record)?;
        }
        Ok(())
    }

    fn write_record(&self, record: &Record) -> Result<(), String> {
        let json = serde_json::to_vec_pretty(record)
            .map_err(|error| format!("Dure's SSH key record can't be written: {error}"))?;
        replace(&self.keys.dir, &self.keys.record_path(), &json)
    }

    /// Adds `line` to Dure's known_hosts, after what the file holds now, and
    /// returns what it held. A line someone removed meanwhile stays removed.
    pub(super) fn add_line(&self, line: &AcceptedLine) -> Result<Vec<u8>, String> {
        let path = self.keys.known_hosts();
        let before = read_bounded(&path)?.unwrap_or_default();
        let mut bytes = before.clone();
        if !bytes.is_empty() && !bytes.ends_with(b"\n") {
            bytes.push(b'\n');
        }
        bytes.extend_from_slice(line.text.as_bytes());
        bytes.push(b'\n');
        replace(&self.keys.dir, &path, &bytes)?;
        Ok(before)
    }

    /// Puts back what Dure's known_hosts held before [`Self::add_line`].
    pub(super) fn restore(&self, before: &[u8]) -> Result<(), String> {
        replace(&self.keys.dir, &self.keys.known_hosts(), before)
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
        Ok(true)
    }
}

/// A first record: the known_hosts name of every SSH Host registered in any
/// channel under `root` starts full. A registry that can't be read makes the
/// whole record full.
fn seeded(root: Option<&Path>) -> Record {
    let mut record = Record::default();
    let Some(root) = root else {
        record.full = true;
        return record;
    };
    let mut registries = vec![root.join("agents.json")];
    if let Ok(channels) = std::fs::read_dir(root.join("channels")) {
        registries.extend(channels.flatten().map(|channel| channel.path().join("agents.json")));
    }
    for registry in registries {
        match read_bounded(&registry) {
            Ok(None) => {}
            Ok(Some(bytes)) => match registered_names(&bytes) {
                Some(names) => {
                    for name in names {
                        record.mark_full(&name);
                    }
                }
                None => record.full = true,
            },
            Err(_) => record.full = true,
        }
    }
    record
}

/// The known_hosts names an `agents.json` registry's SSH Hosts were saved
/// under: the name an alias's key was filed under, and the address's own.
fn registered_names(bytes: &[u8]) -> Option<Vec<String>> {
    let registry: serde_json::Value = serde_json::from_slice(bytes).ok()?;
    let Some(hosts) = registry.get("sshHosts") else {
        return Some(Vec::new());
    };
    let mut names = Vec::new();
    for host in hosts.as_array()? {
        if let Some(name) = host.get("knownHostsName").and_then(serde_json::Value::as_str) {
            names.push(name.to_string());
        }
        let address = host.get("host").and_then(serde_json::Value::as_str)?.to_ascii_lowercase();
        let port = host.get("port").and_then(serde_json::Value::as_u64).unwrap_or(22);
        names.push(if port == 22 { address } else { format!("[{address}]:{port}") });
    }
    Some(names)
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
}

/// How a key came to be accepted.
#[derive(Clone, Copy, Debug)]
pub(super) enum Via {
    /// A fingerprint given on the command line that the server's key matched.
    Fingerprint,
}

impl Via {
    fn word(self) -> &'static str {
        match self {
            Self::Fingerprint => "fingerprint",
        }
    }
}

impl AcceptedLine {
    /// The line that trusts the key `key_type`/`blob` under `name`, which must
    /// have the fingerprint `fingerprint` once written. Refused where a part
    /// could say more than that: a name with a pattern, a comma, a marker or a
    /// space, a key type Dure's SSH clients can't verify, or a key that isn't
    /// the one given.
    pub(super) fn new(
        name: &str,
        key_type: &str,
        blob: &str,
        fingerprint: &str,
        via: Via,
        at: &str,
        host_id: Option<&str>,
    ) -> Result<Self, String> {
        writable_name(name)?;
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
        let mut text = format!(
            "{name} {key_type} {} accepted-in-dure via={} at={at}",
            engine.encode(&wire),
            via.word()
        );
        if let Some(host_id) = host_id.filter(|id| valid_host_id(id)) {
            text.push_str(&format!(" host={host_id}"));
        }
        Ok(Self { text })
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

fn valid_host_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// The file's bytes, `None` where it does not exist.
fn read_bounded(path: &Path) -> Result<Option<Vec<u8>>, String> {
    let file = match File::open(path) {
        Ok(file) => file,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("{} can't be read: {error}", path.display())),
    };
    let size = file
        .metadata()
        .map_err(|error| format!("{} can't be read: {error}", path.display()))?
        .len();
    if size > MAX_FILE_BYTES {
        return Err(format!("{} is larger than Dure reads", path.display()));
    }
    let mut bytes = Vec::new();
    use std::io::Read as _;
    file.take(MAX_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|error| format!("{} can't be read: {error}", path.display()))?;
    Ok(Some(bytes))
}

/// Puts `bytes` at `path` by a rename, owner-only.
fn replace(dir: &Path, path: &Path, bytes: &[u8]) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("{} can't be written: {error}", path.display());
    let mut file = tempfile::Builder::new()
        .prefix(".write-")
        .tempfile_in(dir)
        .map_err(failed)?;
    file.write_all(bytes).map_err(failed)?;
    file.as_file().sync_all().map_err(failed)?;
    file.persist(path).map_err(|error| failed(error.error))?;
    Ok(())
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

    fn key(body: &[u8]) -> (String, String) {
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
            Some("host-1"),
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
            AcceptedLine::new(name, key_type, blob, fingerprint, Via::Fingerprint, "t", None)
                .is_err()
        };
        assert!(refused("db,evil", "ssh-ed25519", &blob, &fingerprint));
        assert!(refused("db", "ssh-dss", &blob, &fingerprint));
        assert!(refused("db", "ssh-rsa", &blob, &fingerprint));
        assert!(refused("db", "ssh-ed25519", &blob, &other));
        assert!(refused("db", "ssh-ed25519", "not base64!", &fingerprint));
        // A host ID that isn't one is left out, never written as given.
        let line =
            AcceptedLine::new("db", "ssh-ed25519", &blob, &fingerprint, Via::Fingerprint, "t", Some("a b"))
                .unwrap();
        assert!(!line.text.contains("host="), "{}", line.text);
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
        let record = keys.lock().unwrap().record().unwrap().of("db");
        assert_eq!(
            record,
            NameRecord {
                shown: BTreeSet::from(["SHA256:a".into(), "SHA256:b".into()]),
                trusted: BTreeSet::from(["SHA256:c".into()]),
                changed: BTreeSet::from(["SHA256:b".into()]),
                full: false,
            }
        );
        assert!(record.replaces());
        assert!(!keys.lock().unwrap().record().unwrap().of("other").replaces());

        let mut full = Record::default();
        for index in 0..=MAX_PER_LIST {
            full.keep("db", Said::Shown(&format!("SHA256:{index}")));
        }
        assert!(full.of("db").full && full.of("db").replaces());
        let mut many = Record::default();
        for index in 0..=MAX_NAMES {
            many.keep(&format!("db{index}"), Said::Shown("SHA256:a"));
        }
        assert!(many.of("anything").replaces());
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
        let mut record = Record::default();
        record.keep("db.example", Said::Shown("SHA256:a"));
        record.keep("db.example", Said::Changed("SHA256:b"));
        assert!(record.printed("SHA256:a") && record.printed("SHA256:b"));
        assert!(!record.printed("SHA256:c"));
        // Under another name of the same server, too.
        assert!(!record.of("10.0.0.5").shown.contains("SHA256:a"));
        assert!(record.printed("SHA256:a"));
    }

    #[test]
    fn a_first_record_starts_every_registered_host_full() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("channels/dev")).unwrap();
        std::fs::write(
            dir.path().join("agents.json"),
            r#"{"version":3,"sshHosts":[{"host":"DB.example","port":22,"knownHostsName":null},
                {"host":"10.0.0.5","port":2222,"knownHostsName":"vm-trust"}]}"#,
        )
        .unwrap();
        std::fs::write(
            dir.path().join("channels/dev/agents.json"),
            r#"{"version":3,"sshHosts":[{"host":"dev.example","port":22}]}"#,
        )
        .unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let record = keys.lock().unwrap().record().unwrap();
        for name in ["db.example", "[10.0.0.5]:2222", "vm-trust", "dev.example"] {
            assert!(record.of(name).replaces(), "{name}");
        }
        assert!(!record.of("new.example").replaces());
        assert!(dir.path().join("ssh-trust.created").exists());

        // A registry that can't be read makes the whole record full.
        let unreadable = tempfile::tempdir().unwrap();
        std::fs::write(unreadable.path().join("agents.json"), b"{not json").unwrap();
        let keys = DureKeys::at(unreadable.path().join("ssh"));
        assert!(keys.lock().unwrap().record().unwrap().of("new.example").replaces());
    }

    #[test]
    fn a_record_or_folder_deleted_comes_back_full() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        assert!(!keys.lock().unwrap().record().unwrap().of("db").replaces());

        std::fs::remove_file(keys.record_path()).unwrap();
        let record = keys.lock().unwrap().record().unwrap();
        assert!(record.of("db").replaces() && record.printed("SHA256:anything"));

        let fresh = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(fresh.path().join("ssh"));
        assert!(!keys.lock().unwrap().record().unwrap().of("db").replaces());
        std::fs::remove_dir_all(fresh.path().join("ssh")).unwrap();
        assert!(keys.lock().unwrap().record().unwrap().of("db").replaces());
    }

    #[test]
    fn a_retired_name_leaves_every_other_line() {
        let dir = tempfile::tempdir().unwrap();
        let keys = DureKeys::at(dir.path().join("ssh"));
        let locked = keys.lock().unwrap();
        for (name, body) in [("db", &b"one"[..]), ("db.example", b"two"), ("db", b"three")] {
            let (blob, fingerprint) = key(body);
            let line = AcceptedLine::new(name, "ssh-ed25519", &blob, &fingerprint, Via::Fingerprint, "t", None)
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
                        None,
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
            AcceptedLine::new("db", "ssh-ed25519", blob, fingerprint, Via::Fingerprint, "t", None)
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
