//! The list of servers this device knows how to reach, persisted as one JSON
//! document.
//!
//! Deliberately dumb: a label, an address, an account, and the SSH host key
//! fingerprint to pin. No private keys — those are separate files in
//! [`crate::identity_store`], so drawing this list never loads key material.
//! No cached discovery results either: a fence caches four fields that move
//! when the Host is replaced, and a stale one attaches to nothing while
//! looking like it should.
//!
//! The module is pure — it takes a path — so it is testable without Tauri,
//! per the "logic in modules, wiring in components" rule in AGENTS.md.

use dure_hub_protocol::catalog::HubBox;
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Document format version.
///
/// 2 adds `host_key_fingerprint`. 3 adds `paired` and
/// `attach_key_confinement`, both written by the pairing flow. Bumped only for
/// a shape change this code cannot read; a *newer* version is refused rather
/// than ignored (see `load`), while an older one is read forward — see
/// `host_key_fingerprint`. `granted_by` and `label_given` came without a bump:
/// an older build reads past them, and an entry without them has a meaning of
/// its own.
pub const STORE_VERSION: u32 = 3;
pub(crate) const STORE_FILE: &str = "servers.json";

/// How confined the phone's attach key is on the server, as reported by the
/// laptop that installed it.
///
/// Text rather than a closed enum, for the reason `catalog::CatalogEnum` is
/// text: a value this build has never seen must render as "unknown", not
/// discard the whole server list. Meaning is applied in exactly one place — the
/// two predicates below — and both are positive, so an unrecognised value is
/// neither confined nor account-wide and the UI says it does not know.
#[derive(Clone, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(transparent)]
pub struct KeyConfinement(pub String);

/// The key is pinned to a `command="…"` forced command, so it can run nothing
/// else on the box.
///
/// This is what `hmux pair` now installs, and it is the honest value for it: the
/// pinned command is `hmux mobile-gateway` with no `--session`, so the key
/// reaches every session that account owns — but it still cannot run anything
/// *else*, which is the distinction this constant names. The reach is reported
/// separately, as `attach::Limitation::PairedKeyReachesEverySession`.
pub const CONFINEMENT_FORCED_COMMAND: &str = "forced_command";

/// The key carries `restrict` but **no** forced command, so it can run any
/// command as that account.
///
/// Not a hypothetical: it is what a user gets who pastes an ordinary key into an
/// `authorized_keys` by hand instead of pairing. It used to also describe paired
/// keys, back when a forced command had to name a session that did not exist yet
/// — that is no longer true, and a paired key is now
/// [`CONFINEMENT_FORCED_COMMAND`]. This value exists so a hand-pasted key cannot
/// look as confined as a paired one.
pub const CONFINEMENT_ACCOUNT_WIDE: &str = "account_wide";

impl KeyConfinement {
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    #[must_use]
    pub fn is_forced_command(&self) -> bool {
        self.0 == CONFINEMENT_FORCED_COMMAND
    }

    #[must_use]
    pub fn is_account_wide(&self) -> bool {
        self.0 == CONFINEMENT_ACCOUNT_WIDE
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct ServerEntry {
    /// Stable identity for the entry, chosen by the client that created it.
    /// Not the hostname: a user may keep two accounts on one box.
    pub id: String,
    /// The ID in a computer's lists, only when the phone needed a separate row.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub computer_id: Option<String>,
    /// User-facing name. Free text.
    pub label: String,
    pub host: String,
    pub port: u16,
    /// The account `ssh` authenticates as. The gateway then runs as this
    /// account, and the whole relay trust chain is premised on it — so it is
    /// required, never inferred from the local username, which on a phone
    /// means nothing.
    pub username: String,
    /// The SSH host key to accept, as `SHA256:…`.
    ///
    /// `#[serde(default)]` so a version-1 document — written before pinning
    /// existed — is read forward with an empty value instead of failing to
    /// parse and taking the whole list with it. Empty is *not* treated as
    /// "accept anything": [`ServerEntry::validate`] leaves it alone so the
    /// entry survives, and `relay::ssh_config` refuses to dial without it. The
    /// alternative — validating it here — would turn every pre-existing entry
    /// into an unreadable document, which is the silent-data-loss failure
    /// `load` exists to avoid.
    #[serde(default)]
    pub host_key_fingerprint: String,
    /// True when this entry arrived from a pairing rather than being typed in.
    ///
    /// The distinction is not cosmetic: a paired entry's keys were installed on
    /// the server by the laptop, so "delete this server" also throws away
    /// access that nothing on the phone can restore. A hand-entered one can be
    /// retyped.
    #[serde(default)]
    pub paired: bool,
    /// What the pairing said about the attach key's `authorized_keys` line.
    /// Empty for a hand-entered server, where this client knows nothing about
    /// the line and must not guess.
    #[serde(default)]
    pub attach_key_confinement: KeyConfinement,
    /// The computers whose QR granted this server, as the ids of their
    /// [`crate::hub_store::HubEntry`]. The server goes when the last of them
    /// removes this phone ([`crate::unpair`]).
    ///
    /// More than one is ordinary: a host from `~/.ssh/config` gets its id from
    /// its alias, so two computers that list the same server grant one row.
    ///
    /// Empty when no computer is known: a typed-in server, one paired without a
    /// computer's QR (`hmux pair` on its own, or offline), and every entry
    /// stored before this field existed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub granted_by: Vec<String>,
    /// True when the person explicitly gave this paired server a custom name on
    /// this phone (#2690). Kept across edits that leave the name untouched and
    /// across re-pairing for the same account; cleared when the person empties
    /// the name field so the server follows the computer again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub label_given: bool,
}

/// How the phone's server-edit form changed the name field (#2690).
#[derive(Clone, Copy, Debug, Eq, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum LabelEdit {
    /// Name field was untouched: preserve the stored name and `label_given`.
    Keep,
    /// Person typed a non-empty name: save it and mark `label_given` on paired entries.
    Given,
    /// Person emptied the optional name field: clear `label_given` and adopt the
    /// computer's stored name at once if known, else keep the fallback address.
    Clear,
}

#[derive(Clone, Debug, Eq, PartialEq, Deserialize, Serialize)]
pub struct ServerDocument {
    pub version: u32,
    pub servers: Vec<ServerEntry>,
}

impl ServerDocument {
    #[must_use]
    pub fn empty() -> Self {
        Self {
            version: STORE_VERSION,
            servers: Vec::new(),
        }
    }

    /// Only the presentation carries the computer name. In particular an edit
    /// always starts with the bare label, even while a twin exists.
    pub(crate) fn display_label(
        &self,
        row: &ServerEntry,
        hubs: &[crate::hub_store::HubEntry],
    ) -> String {
        if self
            .servers
            .iter()
            .any(|other| other.id != row.id && other.label == row.label)
        {
            let first = hubs
                .iter()
                .filter(|hub| row.granted_by.contains(&hub.id))
                .map(|hub| hub.box_label.trim())
                .filter(|name| !name.is_empty())
                // Same case-insensitive order and spelling tie-break as sortHubs.
                .min_by(|a, b| {
                    a.to_lowercase()
                        .encode_utf16()
                        .cmp(b.to_lowercase().encode_utf16())
                        .then_with(|| a.encode_utf16().cmp(b.encode_utf16()))
                });
            if let Some(name) = first {
                return format!("{} · {name}", row.label);
            }
        }
        row.label.clone()
    }

    /// Resolve before writing a key. Matching the account first lets a grant
    /// join any existing row, including a second one under the same alias.
    fn resolve(&self, entry: &mut ServerEntry, source: Source) -> Option<&ServerEntry> {
        let invitation = matches!(source, Source::Invitation);
        let mut named = self
            .servers
            .iter()
            .filter(|row| row.computer_id() == entry.id);
        // An anonymous invitation can only own an anonymous row. Lists
        // never claim one, even when its account happens to match.
        let mut granted = named
            .clone()
            .filter(|row| !entry.granted_by.is_empty() && !row.granted_by.is_empty());
        let held = granted
            .clone()
            .find(|row| row.is_same_account(entry))
            .or_else(|| granted.find(|row| row.granted_by == entry.granted_by))
            .or_else(|| named.find(|row| !row.paired || invitation && row.granted_by.is_empty()));

        let occupied = |id: &str| self.servers.iter().any(|row| row.id == id);
        let id = if let Some(row) = held {
            row.id.clone()
        } else if !entry.id.starts_with(ROW_PREFIX) && !occupied(&entry.id) {
            return None;
        } else {
            // Reserve the namespace even for a wire ID that looks exactly
            // like a phone ID. Never displace an existing row or its key.
            let mut slot = 1;
            loop {
                let candidate = format!("{ROW_PREFIX}{slot}:{}", entry.id);
                if !occupied(&candidate) {
                    break candidate;
                }
                slot += 1;
            }
        };
        if id != entry.id {
            entry.computer_id = Some(std::mem::replace(&mut entry.id, id));
        }
        held
    }
}

// Phone additions use UUIDs and SSH aliases use host-ssh-config-… . The
// suffix is reversible even if a previous build drops the optional field.
// identity_store hashes the entire string, so no part becomes a path.
const ROW_PREFIX: &str = "dure:mobile:";

#[derive(Debug)]
pub enum ServerStoreError {
    /// The file exists but is not a document this build can read. Never
    /// downgraded to "no servers" — see `load`.
    Unreadable {
        detail: String,
    },
    UnsupportedVersion {
        found: u32,
        supported: u32,
    },
    DuplicateId {
        id: String,
    },
    InvalidEntry {
        field: &'static str,
        detail: String,
    },
    Io {
        operation: &'static str,
        source: io::Error,
    },
}

impl std::fmt::Display for ServerStoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unreadable { detail } => {
                write!(formatter, "server list is not readable: {detail}")
            }
            Self::UnsupportedVersion { found, supported } => write!(
                formatter,
                "server list version {found} is newer than this build supports ({supported})"
            ),
            Self::DuplicateId { id } => write!(formatter, "duplicate server id: {id}"),
            Self::InvalidEntry { field, detail } => {
                write!(formatter, "invalid server {field}: {detail}")
            }
            Self::Io { operation, source } => {
                write!(formatter, "{operation} failed: {source}")
            }
        }
    }
}

impl std::error::Error for ServerStoreError {}

impl ServerEntry {
    pub(crate) fn computer_id(&self) -> &str {
        self.computer_id.as_deref().unwrap_or(&self.id)
    }

    /// An ID can come from an alias that two computers use for different
    /// servers, so only the account says whether two rows are the same one.
    pub(crate) fn is_same_account(&self, held: &ServerEntry) -> bool {
        self.username == held.username && self.host_key_fingerprint == held.host_key_fingerprint
    }

    /// Keeps the computers that granted `held`, the row this pairing replaces.
    ///
    /// This phone pairs with one key, so when another computer grants the same
    /// account on the same server, both grants open it. They do not when the
    /// row now names another account. A pairing that names no computer keeps
    /// none either: any computer may have made it, and an offline one brings a
    /// key of its own, which the earlier grants do not cover.
    fn join_grants(&mut self, held: &ServerEntry) {
        if self.granted_by.is_empty() || !self.is_same_account(held) {
            return;
        }
        for computer in &held.granted_by {
            if !self.granted_by.contains(computer) {
                self.granted_by.push(computer.clone());
            }
        }
    }

    /// Keeps a phone-given custom name across re-pairing for the same account
    /// (`username` and pinned host key), matching [`Self::join_grants`] (#2690).
    fn keep_given_label(&mut self, held: &ServerEntry) {
        if self.is_same_account(held) && held.label_given {
            self.label.clone_from(&held.label);
            self.label_given = true;
        }
    }

    /// Rejects entries that cannot describe a reachable account.
    ///
    /// Port 0 is refused explicitly: it is a valid `u16` and a valid "let the
    /// kernel pick" bind port, so it round-trips through serde without
    /// complaint and only fails much later, at connect, as an opaque error.
    pub fn validate(&self) -> Result<(), ServerStoreError> {
        for (field, value) in [
            ("id", &self.id),
            ("label", &self.label),
            ("host", &self.host),
            ("username", &self.username),
        ] {
            if value.trim().is_empty() {
                return Err(ServerStoreError::InvalidEntry {
                    field,
                    detail: "must not be empty".to_string(),
                });
            }
        }
        if self.port == 0 {
            return Err(ServerStoreError::InvalidEntry {
                field: "port",
                detail: "must not be 0".to_string(),
            });
        }
        Ok(())
    }
}

/// Reads the document at `path`.
///
/// A missing file is an empty list — that is first launch, not a fault.
///
/// Anything else that fails to parse is an **error**, never an empty list.
/// Returning `Ok(empty)` for a corrupt file is indistinguishable in the UI
/// from "you have not added a server yet", so the user re-enters everything
/// and the next save overwrites the file that was merely unparsed. The
/// user-visible cost of the honest answer is one error banner; the cost of the
/// convenient one is silent data loss.
pub fn load(path: &Path) -> Result<ServerDocument, ServerStoreError> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(ServerDocument::empty());
        }
        Err(source) => {
            return Err(ServerStoreError::Io {
                operation: "read server list",
                source,
            });
        }
    };

    let mut document: ServerDocument =
        serde_json::from_slice(&bytes).map_err(|error| ServerStoreError::Unreadable {
            detail: error.to_string(),
        })?;

    if document.version > STORE_VERSION {
        return Err(ServerStoreError::UnsupportedVersion {
            found: document.version,
            supported: STORE_VERSION,
        });
    }

    validate_document(&document)?;
    for row in &mut document.servers {
        if row.paired && row.computer_id.is_none() {
            row.computer_id = row
                .id
                .strip_prefix(ROW_PREFIX)
                .and_then(|id| id.split_once(':'))
                .filter(|(slot, original)| slot.parse::<usize>().is_ok() && !original.is_empty())
                .map(|(_, original)| original.to_owned());
        }
    }
    Ok(document)
}

/// Writes the document at `path` via a temp file and a rename.
///
/// The rename is what makes a crash mid-save leave the previous list intact
/// instead of a truncated one, which `load` would then refuse.
pub fn save(path: &Path, document: &ServerDocument) -> Result<(), ServerStoreError> {
    validate_document(document)?;

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|source| ServerStoreError::Io {
            operation: "create server list directory",
            source,
        })?;
    }

    let serialized =
        serde_json::to_vec_pretty(document).map_err(|error| ServerStoreError::Unreadable {
            detail: error.to_string(),
        })?;

    let temporary = temporary_path(path);
    fs::write(&temporary, &serialized).map_err(|source| ServerStoreError::Io {
        operation: "write server list",
        source,
    })?;
    fs::rename(&temporary, path).map_err(|source| ServerStoreError::Io {
        operation: "commit server list",
        source,
    })
}

/// Inserts or replaces `entry` by id and persists.
///
/// Who granted the server and whether a custom name was given on this phone
/// stay as recorded: the low-level form entry does not carry them.
pub fn upsert(path: &Path, entry: ServerEntry) -> Result<ServerDocument, ServerStoreError> {
    entry.validate()?;
    let mut document = load(path)?;
    match document.servers.iter_mut().find(|held| held.id == entry.id) {
        Some(held) => {
            let granted_by = std::mem::take(&mut held.granted_by);
            let label_given = held.label_given || entry.label_given;
            *held = ServerEntry {
                computer_id: held.computer_id.take(),
                granted_by,
                label_given,
                ..entry
            };
        }
        None => document.servers.push(entry),
    }
    document.version = STORE_VERSION;
    save(path, &document)?;
    Ok(document)
}

/// Persists an edit from the phone's server form with explicit name-field
/// intent (`LabelEdit`), so a port-only save never overwrites a concurrent
/// desktop rename and emptying the optional name field returns a paired server
/// to following the desktop (#2690).
pub fn save_edit(
    path: &Path,
    mut entry: ServerEntry,
    label_edit: LabelEdit,
    fallback_boxes: &[HubBox],
) -> Result<ServerDocument, ServerStoreError> {
    entry.validate()?;
    let mut document = load(path)?;
    match document.servers.iter_mut().find(|held| held.id == entry.id) {
        Some(held) => {
            let granted_by = std::mem::take(&mut held.granted_by);
            entry.computer_id.clone_from(&held.computer_id);
            match label_edit {
                LabelEdit::Keep => {
                    entry.label.clone_from(&held.label);
                    entry.label_given = held.label_given;
                }
                LabelEdit::Given => {
                    entry.label_given = entry.paired;
                }
                LabelEdit::Clear => {
                    entry.label_given = false;
                    if entry.paired {
                        if let Some(label) = box_label_for(&entry, fallback_boxes) {
                            entry.label = label.to_string();
                        }
                    }
                }
            }
            *held = ServerEntry {
                granted_by,
                ..entry
            };
        }
        None => {
            entry.label_given = matches!(label_edit, LabelEdit::Given) && entry.paired;
            document.servers.push(entry);
        }
    }
    document.version = STORE_VERSION;
    save(path, &document)?;
    Ok(document)
}

/// Takes a paired inventory into the list, in one save.
///
/// Each inventory speaks only for the servers it names.
/// Withdrawing one computer's grants is a separate step.
///
/// One save for the whole batch, not one per server, so a failure part-way
/// leaves the previous list whole rather than half the inventory.
pub fn adopt(path: &Path, incoming: Vec<ServerEntry>) -> Result<ServerDocument, ServerStoreError> {
    let mut document = load(path)?;
    adopt_into(&mut document, incoming, Source::Invitation)?;
    save(path, &document)?;
    Ok(document)
}

#[derive(Clone, Copy)]
pub(crate) enum Source {
    Invitation,
    FirstList,
    List,
}

#[derive(Default)]
pub(crate) struct Changes {
    pub incoming: Vec<ServerEntry>,
    pub gone: Vec<String>,
}

/// Apply a batch to a loaded document so withdrawals can share the same save.
/// Return the actual phone rows for key storage and pairing feedback.
pub(crate) fn adopt_into(
    document: &mut ServerDocument,
    incoming: Vec<ServerEntry>,
    source: Source,
) -> Result<Changes, ServerStoreError> {
    for entry in &incoming {
        entry.validate()?;
    }
    let mut changes = Changes::default();
    for mut entry in incoming {
        let computer = entry.granted_by.first().cloned();
        if let Some(held) = document.resolve(&mut entry, source) {
            if !matches!(source, Source::Invitation) && !held.paired {
                continue;
            }
            if matches!(source, Source::FirstList)
                && computer
                    .as_ref()
                    .is_some_and(|id| held.granted_by.contains(id))
            {
                continue;
            }
            entry.join_grants(held);
            entry.keep_given_label(held);
        }
        // The grant may have moved off a shared account, or onto a row
        // another computer already granted. Only one row keeps it.
        if let Some(computer) = computer {
            changes
                .gone
                .extend(take_back_where(document, &computer, false, |row| {
                    row.id != entry.id && row.computer_id() == entry.computer_id()
                }));
        }
        match document.servers.iter_mut().find(|held| held.id == entry.id) {
            Some(held) => *held = entry.clone(),
            None => document.servers.push(entry.clone()),
        }
        changes.incoming.push(entry);
    }
    if !changes.incoming.is_empty() {
        document.version = STORE_VERSION;
    }
    Ok(changes)
}

fn box_label_for<'a>(server: &ServerEntry, boxes: &'a [HubBox]) -> Option<&'a str> {
    boxes.iter().find_map(|boxed| {
        let matches = boxed
            .account
            .is_reached_as(&server.username, &server.host_key_fingerprint);
        matches
            .then_some(boxed.box_label.as_deref())
            .flatten()
            .filter(|label| !label.is_empty())
    })
}

/// Updates stored SSH server labels from paired computers' `HubBox` display
/// names (#2690). Hand-entered servers (`paired: false`) and paired servers
/// renamed on this phone (`label_given: true`) keep their names. `true` when
/// any server's label changed.
pub fn apply_box_labels(document: &mut ServerDocument, boxes: &[HubBox]) -> bool {
    if boxes.is_empty() {
        return false;
    }
    let mut changed = false;
    for server in &mut document.servers {
        if !server.paired || server.label_given {
            continue;
        }
        if let Some(label) = box_label_for(server, boxes) {
            if server.label != label {
                server.label = label.to_string();
                changed = true;
            }
        }
    }
    changed
}

/// Persists any server label changes learned from paired computers' boxes.
pub fn rename_from_boxes(path: &Path, boxes: &[HubBox]) -> Result<bool, ServerStoreError> {
    if boxes.is_empty() {
        return Ok(false);
    }
    let mut document = load(path)?;
    if !apply_box_labels(&mut document, boxes) {
        return Ok(false);
    }
    document.version = STORE_VERSION;
    save(path, &document)?;
    Ok(true)
}

/// Takes back what `computer` granted, and names the servers that go with it.
///
/// A server goes when no other computer granted it. One with no computer on
/// record may be any computer's, so it goes only with the last one
/// (`last_computer`). A hand-entered server always stays: no computer granted
/// it, and its key is the person's own.
///
/// The ids come back so the caller can delete the matching key files: a key
/// left behind after its server is gone is key material with no purpose.
pub fn take_back(
    document: &mut ServerDocument,
    computer: &str,
    last_computer: bool,
) -> Vec<String> {
    take_back_where(document, computer, last_computer, |_| true)
}

pub(crate) fn take_back_where(
    document: &mut ServerDocument,
    computer: &str,
    last_computer: bool,
    withdraw: impl Fn(&ServerEntry) -> bool,
) -> Vec<String> {
    let mut gone = Vec::new();
    document.servers.retain_mut(|entry| {
        if !withdraw(entry) {
            return true;
        }
        let unknown = entry.granted_by.is_empty();
        entry.granted_by.retain(|granted| granted != computer);
        let goes = entry.paired && entry.granted_by.is_empty() && (!unknown || last_computer);
        if goes {
            gone.push(entry.id.clone());
        }
        !goes
    });
    gone
}

/// Removes the entry with `id` and persists. Removing an absent id succeeds:
/// the caller asked for a state, not for a transition.
pub fn remove(path: &Path, id: &str) -> Result<ServerDocument, ServerStoreError> {
    let mut document = load(path)?;
    document.servers.retain(|entry| entry.id != id);
    save(path, &document)?;
    Ok(document)
}

fn validate_document(document: &ServerDocument) -> Result<(), ServerStoreError> {
    let mut seen: Vec<&str> = Vec::with_capacity(document.servers.len());
    for entry in &document.servers {
        entry.validate()?;
        if seen.contains(&entry.id.as_str()) {
            return Err(ServerStoreError::DuplicateId {
                id: entry.id.clone(),
            });
        }
        seen.push(entry.id.as_str());
    }
    Ok(())
}

fn temporary_path(path: &Path) -> PathBuf {
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    path.with_file_name(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: &str) -> ServerEntry {
        ServerEntry {
            id: id.to_string(),
            computer_id: None,
            label: "작업 서버".to_string(),
            host: "box.example".to_string(),
            port: 22,
            username: "kattpish".to_string(),
            host_key_fingerprint: "SHA256:AAAABBBBCCCC".to_string(),
            paired: false,
            attach_key_confinement: KeyConfinement::default(),
            granted_by: Vec::new(),
            label_given: false,
        }
    }

    fn paired_entry(id: &str) -> ServerEntry {
        ServerEntry {
            paired: true,
            attach_key_confinement: KeyConfinement(CONFINEMENT_ACCOUNT_WIDE.to_string()),
            ..entry(id)
        }
    }

    /// A version-2 document predates the pairing flow entirely. Refusing it
    /// would delete a hand-entered list on upgrade.
    #[test]
    fn a_version_2_document_is_read_forward_as_not_paired() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");
        fs::write(
            &path,
            br#"{"version":2,"servers":[{"id":"a","label":"L","host":"h","port":22,
                "username":"u","host_key_fingerprint":"SHA256:x"}]}"#,
        )
        .expect("seed a version 2 document");

        let document = load(&path).expect("an older document must still load");

        assert!(!document.servers[0].paired);
        assert_eq!(document.servers[0].attach_key_confinement.as_str(), "");
    }

    /// A confinement value this build has never seen must not take the list
    /// down with it, and must not read as either known state.
    #[test]
    fn an_unrecognised_confinement_is_neither_confined_nor_account_wide() {
        let unknown = KeyConfinement("sandboxed_v2".to_string());

        assert!(!unknown.is_forced_command());
        assert!(!unknown.is_account_wide());
    }

    /// The property the whole "the laptop is gone afterwards" premise rests
    /// on: adopting an inventory must not be able to remove reachability the
    /// phone already had. A replace-the-list implementation passes every other
    /// test here and fails this one.
    #[test]
    fn adopting_an_inventory_keeps_servers_the_inventory_does_not_mention() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");
        upsert(&path, entry("hand-typed")).expect("seed a hand-entered server");

        let document = adopt(&path, vec![paired_entry("from-laptop")]).expect("adopt");

        let ids: Vec<_> = document
            .servers
            .iter()
            .map(|server| server.id.as_str())
            .collect();
        assert_eq!(ids, vec!["hand-typed", "from-laptop"]);
    }

    #[test]
    fn adopting_replaces_a_server_the_inventory_names_again() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");
        adopt(&path, vec![paired_entry("box")]).expect("first pairing");

        let mut moved = paired_entry("box");
        moved.host = "box-2.example".to_string();
        moved.attach_key_confinement = KeyConfinement(CONFINEMENT_FORCED_COMMAND.to_string());
        let document = adopt(&path, vec![moved.clone()]).expect("second pairing");

        assert_eq!(document.servers, vec![moved]);
        assert!(document.servers[0]
            .attach_key_confinement
            .is_forced_command());
    }

    /// A malformed entry must not be written and must not be half-written.
    /// The batch is validated before `load`, so the previous list is still on
    /// disk untouched.
    #[test]
    fn one_invalid_server_refuses_the_whole_inventory() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");
        upsert(&path, entry("kept")).expect("seed");
        let mut broken = paired_entry("broken");
        broken.port = 0;

        let error = adopt(&path, vec![paired_entry("good"), broken])
            .expect_err("an unusable entry must refuse the batch");

        assert!(
            matches!(error, ServerStoreError::InvalidEntry { field: "port", .. }),
            "unexpected error: {error:?}"
        );
        let reloaded = load(&path).expect("reload");
        assert_eq!(reloaded.servers, vec![entry("kept")]);
    }

    /// A list written before host-key pinning existed must survive the
    /// upgrade. Refusing it would mean the user's servers vanish and the next
    /// save overwrites the file that was merely unparsed — the same
    /// silent-data-loss shape `load` refuses for a corrupt file.
    #[test]
    fn a_version_1_document_is_read_forward_with_an_empty_fingerprint() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");
        fs::write(
            &path,
            br#"{"version":1,"servers":[{"id":"a","label":"L","host":"h","port":22,"username":"u"}]}"#,
        )
        .expect("seed a version 1 document");

        let document = load(&path).expect("an older document must still load");

        assert_eq!(document.servers.len(), 1);
        assert_eq!(document.servers[0].host_key_fingerprint, "");
    }

    #[test]
    fn missing_store_is_an_empty_list_not_an_error() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");

        let document = load(&path).expect("first launch must not fail");

        assert_eq!(document, ServerDocument::empty());
    }

    #[test]
    fn corrupt_store_refuses_rather_than_reporting_no_servers() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");
        fs::write(&path, b"{ this is not json").expect("seed corrupt file");

        let error = load(&path).expect_err("a corrupt list must not read as an empty list");

        assert!(
            matches!(error, ServerStoreError::Unreadable { .. }),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn newer_document_version_refuses_instead_of_dropping_unknown_entries() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");
        fs::write(&path, br#"{"version":99,"servers":[]}"#).expect("seed future document");

        let error = load(&path).expect_err("a future document must be refused");

        assert!(
            matches!(
                error,
                ServerStoreError::UnsupportedVersion {
                    found: 99,
                    supported: STORE_VERSION
                }
            ),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn duplicate_ids_are_refused_on_read() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");
        let document = ServerDocument {
            version: STORE_VERSION,
            servers: vec![entry("a"), entry("a")],
        };
        fs::write(&path, serde_json::to_vec(&document).expect("encode")).expect("seed");

        let error = load(&path).expect_err("duplicate ids must be refused");

        assert!(
            matches!(error, ServerStoreError::DuplicateId { .. }),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn upsert_replaces_by_id_and_survives_a_reload() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");

        upsert(&path, entry("a")).expect("insert");
        let mut renamed = entry("a");
        renamed.label = "이름 바꾼 서버".to_string();
        upsert(&path, renamed.clone()).expect("replace");
        upsert(&path, entry("b")).expect("insert second");

        let reloaded = load(&path).expect("reload");

        assert_eq!(reloaded.servers, vec![renamed, entry("b")]);
    }

    #[test]
    fn remove_is_idempotent() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");
        upsert(&path, entry("a")).expect("insert");

        remove(&path, "a").expect("first remove");
        let document = remove(&path, "a").expect("removing an absent id is not an error");

        assert!(document.servers.is_empty());
    }

    #[test]
    fn port_zero_is_refused_even_though_it_is_a_valid_u16() {
        let mut candidate = entry("a");
        candidate.port = 0;

        let error = candidate.validate().expect_err("port 0 must be refused");

        assert!(
            matches!(error, ServerStoreError::InvalidEntry { field: "port", .. }),
            "unexpected error: {error:?}"
        );
    }

    #[test]
    fn a_blank_username_is_refused_because_the_relay_trust_chain_needs_it() {
        let mut candidate = entry("a");
        candidate.username = "   ".to_string();

        let error = candidate
            .validate()
            .expect_err("blank username must be refused");

        assert!(
            matches!(
                error,
                ServerStoreError::InvalidEntry {
                    field: "username",
                    ..
                }
            ),
            "unexpected error: {error:?}"
        );
    }

    fn granted(computers: &[&str]) -> ServerEntry {
        ServerEntry {
            granted_by: computers.iter().map(|id| id.to_string()).collect(),
            ..paired_entry("box")
        }
    }

    #[test]
    fn a_server_goes_with_the_last_computer_that_granted_it() {
        let mut document = ServerDocument {
            version: STORE_VERSION,
            servers: vec![granted(&["laptop", "desktop"])],
        };

        assert!(take_back(&mut document, "laptop", false).is_empty());
        assert_eq!(document.servers, [granted(&["desktop"])]);
        assert_eq!(take_back(&mut document, "desktop", false), ["box"]);
        assert!(document.servers.is_empty());
    }

    #[test]
    fn a_hand_entered_server_is_never_taken_back() {
        let mut document = ServerDocument {
            version: STORE_VERSION,
            servers: vec![paired_entry("from-laptop"), entry("typed-by-hand")],
        };

        assert_eq!(take_back(&mut document, "laptop", true), ["from-laptop"]);
        assert_eq!(document.servers, [entry("typed-by-hand")]);
    }

    #[test]
    fn only_twins_name_the_first_listed_granting_computer() {
        let mut servers = ServerDocument::empty();
        let mut first = granted(&["studio"]);
        first.label = "build".into();
        let mut second = granted(&["travel", "mac", "lower"]);
        second.id = "second".into();
        second.label = "build".into();
        let hubs: Vec<crate::hub_store::HubEntry> = [
            ("travel", "여행"),
            ("lower", "macbook pro"),
            ("studio", " Studio Mac "),
            ("mac", "MacBook Pro"),
        ]
        .map(|(id, name)| {
            serde_json::from_value(serde_json::json!({
                "id":id, "box_label":name, "endpoint":"example:1", "fingerprint":id, "token":""
            }))
            .unwrap()
        })
        .into();
        servers.servers.push(first);
        assert_eq!(servers.display_label(&servers.servers[0], &hubs), "build");
        servers.servers.push(second);
        assert_eq!(
            servers.display_label(&servers.servers[0], &hubs),
            "build · Studio Mac"
        );
        assert_eq!(
            servers.display_label(&servers.servers[1], &hubs),
            "build · MacBook Pro"
        );
        assert_eq!(servers.display_label(&servers.servers[0], &[]), "build");
        servers.servers[1].label = "Mine".into();
        servers.servers[1].label_given = true;
        assert_eq!(servers.display_label(&servers.servers[0], &hubs), "build");
        assert_eq!(servers.display_label(&servers.servers[1], &hubs), "Mine");
    }

    #[test]
    fn a_second_invitation_keeps_its_row_across_pairings_and_account_changes() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("servers.json");
        let first = granted(&["laptop"]);
        adopt(&path, vec![first.clone()]).unwrap();
        let mut second = granted(&["desktop"]);
        second.username = "another".into();
        let rows = adopt(&path, vec![second.clone()]).unwrap().servers;
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0], first);
        assert_ne!(rows[1].id, first.id);
        let id = &rows[1].id;
        for user in ["another", "new"] {
            second.username = user.into();
            let paired = adopt(&path, vec![second.clone()]).unwrap().servers;
            assert_eq!(paired.len(), 2);
            assert_eq!(paired[0], first);
            assert_eq!(&paired[1].id, id);
            assert_eq!(paired[1].username, user);
        }
        let mut alias = granted(&["laptop"]);
        alias.id = id.clone();
        let with_alias = adopt(&path, vec![alias]).unwrap().servers;
        assert_eq!(with_alias.len(), 3);
        assert_eq!(with_alias[1].granted_by, ["desktop"]);
    }

    #[test]
    fn an_invitation_can_update_a_manual_or_unattributed_row() {
        for stored in [entry("box"), paired_entry("box")] {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("servers.json");
            upsert(&path, stored).unwrap();
            let mut incoming = granted(&["desktop"]);
            incoming.username = "another".into();
            assert_eq!(
                adopt(&path, vec![incoming.clone()]).unwrap().servers,
                [incoming]
            );
        }
    }

    /// Two computers with the same alias in `~/.ssh/config` grant one row.
    #[test]
    fn a_server_two_computers_grant_records_both() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");
        let pair = |entry| adopt(&path, vec![entry]).expect("pair").servers;
        pair(granted(&["laptop"]));

        assert_eq!(
            pair(granted(&["desktop"])),
            [granted(&["desktop", "laptop"])]
        );
        assert_eq!(
            pair(granted(&["laptop"])),
            [granted(&["laptop", "desktop"])]
        );

        // The same alias for another server, or another account: the laptop's
        // grant does not open what the row names now.
        let elsewhere = ServerEntry {
            host_key_fingerprint: "SHA256:another".to_string(),
            ..granted(&["desktop"])
        };
        let split = pair(elsewhere.clone());
        assert_eq!(split.len(), 2);
        assert_eq!(split[0], granted(&["laptop"]));
        assert_eq!(split[1].granted_by, ["desktop"]);
        assert!(split[1].is_same_account(&elsewhere));
        let account = ServerEntry {
            host_key_fingerprint: "SHA256:another".to_string(),
            username: "another".to_string(),
            ..granted(&["laptop"])
        };
        assert_eq!(pair(account.clone()), [account, split[1].clone()]);
    }

    #[test]
    fn an_edit_keeps_the_grant_and_an_offline_pairing_cannot_replace_it() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");
        adopt(&path, vec![granted(&["laptop"])]).expect("pair with the laptop");

        let mut renamed = paired_entry("box");
        renamed.label = "Build box".to_string();
        let edited = upsert(&path, renamed).expect("edit on the screen").servers;
        assert_eq!(edited[0].label, "Build box");
        assert_eq!(edited[0].granted_by, ["laptop"]);

        let repaired = adopt(&path, vec![paired_entry("box")]).expect("pair offline");
        assert_eq!(repaired.servers.len(), 2);
        assert_eq!(repaired.servers[0], edited[0]);
        assert!(repaired.servers[1].granted_by.is_empty());
        assert_ne!(repaired.servers[1].id, "box");
    }

    /// Every phone in use has a list without `granted_by`, and released builds
    /// refuse a newer document version.
    #[test]
    fn an_entry_without_a_computer_is_stored_as_released_builds_store_it() {
        let stored = serde_json::to_value(paired_entry("box")).expect("encode");

        assert!(stored.get("granted_by").is_none());
        let read: ServerEntry = serde_json::from_value(stored).expect("decode");
        assert_eq!(read, paired_entry("box"));
        assert_eq!(STORE_VERSION, 3);
    }

    #[test]
    fn desktop_box_labels_rename_matching_servers_and_persist() {
        let directory = tempfile::tempdir().expect("tempdir");
        let path = directory.path().join("servers.json");
        let fp = format!("SHA256:{}", "A".repeat(43));
        let box_named = |label: &str| {
            HubBox::checked(
                "host-1".into(),
                dure_hub_protocol::offer::HostMachine {
                    user: "kattpish".into(),
                    host_key_fingerprints: vec![fp.clone()],
                },
            )
            .unwrap()
            .with_label(label)
        };

        // 1. Hand-entered server (paired: false) is never renamed by desktop catalogs.
        let mut typed = entry("typed");
        typed.label = "My Hand-Typed Name".to_string();
        typed.host_key_fingerprint = fp.clone();
        upsert(&path, typed).expect("save typed");

        // 2. Paired server never renamed on the phone follows the desktop.
        let mut paired = paired_entry("box");
        paired.host_key_fingerprint = fp.clone();
        adopt(&path, vec![paired.clone()]).expect("pair");

        let renamed = box_named("Renamed Build Box");
        assert!(rename_from_boxes(&path, std::slice::from_ref(&renamed)).unwrap());
        let loaded = load(&path).unwrap();
        assert_eq!(loaded.servers[0].label, "My Hand-Typed Name");
        assert_eq!(loaded.servers[1].label, "Renamed Build Box");
        assert!(!loaded.servers[1].label_given);
        // Second call with the same label does not rewrite.
        assert!(!rename_from_boxes(&path, std::slice::from_ref(&renamed)).unwrap());

        // 3. Port-only save after a desktop rename (form opened with stale name)
        // keeps the desktop's new name and leaves label_given false.
        let mut port_only = paired.clone();
        port_only.label = "작업 서버".to_string(); // stale name from when form opened
        port_only.port = 2222;
        save_edit(&path, port_only, LabelEdit::Keep, &[]).expect("port-only save");
        let after_port = load(&path).unwrap();
        assert_eq!(after_port.servers[1].port, 2222);
        assert_eq!(after_port.servers[1].label, "Renamed Build Box");
        assert!(!after_port.servers[1].label_given);
        let renamed_again = box_named("Second Desktop Name");
        assert!(rename_from_boxes(&path, std::slice::from_ref(&renamed_again)).unwrap());
        assert_eq!(load(&path).unwrap().servers[1].label, "Second Desktop Name");

        // 4. Editing the name on the phone sets label_given; catalogs leave it alone.
        let mut phone_named = after_port.servers[1].clone();
        phone_named.label = "Phone Custom Name".to_string();
        save_edit(&path, phone_named, LabelEdit::Given, &[]).expect("phone rename");
        let after_phone = load(&path).unwrap();
        assert_eq!(after_phone.servers[1].label, "Phone Custom Name");
        assert!(after_phone.servers[1].label_given);
        assert!(!rename_from_boxes(&path, &[box_named("Third Desktop Name")]).unwrap());
        assert_eq!(load(&path).unwrap().servers[1].label, "Phone Custom Name");

        // 5. Re-pairing (adopt) keeps phone-given name & flag for the same account,
        // and drops them when the row now names a different account.
        adopt(&path, vec![paired.clone()]).expect("re-pair same account");
        let after_repair = load(&path).unwrap();
        assert_eq!(after_repair.servers[1].label, "Phone Custom Name");
        assert!(after_repair.servers[1].label_given);

        // 6. Emptying the name field clears label_given and immediately adopts
        // the desktop's stored name when present, or else falls back to address
        // and follows the next catalog.
        let mut cleared = after_repair.servers[1].clone();
        cleared.label = cleared.host.clone();
        save_edit(
            &path,
            cleared.clone(),
            LabelEdit::Clear,
            &[box_named("Desktop Stored Name")],
        )
        .expect("clear with stored box");
        let after_clear = load(&path).unwrap();
        assert_eq!(after_clear.servers[1].label, "Desktop Stored Name");
        assert!(!after_clear.servers[1].label_given);

        // Emptying when no desktop box is stored falls back to address until next catalog.
        let mut phone_named_2 = after_clear.servers[1].clone();
        phone_named_2.label = "Temp Phone Name".to_string();
        save_edit(&path, phone_named_2, LabelEdit::Given, &[]).expect("phone rename 2");
        save_edit(&path, cleared, LabelEdit::Clear, &[]).expect("clear without box");
        let after_clear_no_box = load(&path).unwrap();
        assert_eq!(after_clear_no_box.servers[1].label, "box.example");
        assert!(!after_clear_no_box.servers[1].label_given);
        assert!(rename_from_boxes(&path, &[box_named("Back To Desktop")]).unwrap());
        assert_eq!(load(&path).unwrap().servers[1].label, "Back To Desktop");

        // Re-pairing with a different account does NOT keep a previous phone-given name.
        let mut phone_named_3 = load(&path).unwrap().servers[1].clone();
        phone_named_3.label = "Account A Name".to_string();
        save_edit(&path, phone_named_3, LabelEdit::Given, &[]).expect("phone rename 3");
        let mut other_account = paired.clone();
        other_account.username = "other".to_string();
        other_account.label = "Other Account Box".to_string();
        adopt(&path, vec![other_account]).expect("adopt other account");
        let after_other = load(&path).unwrap();
        assert_eq!(after_other.servers[1].label, "Other Account Box");
        assert!(!after_other.servers[1].label_given);
    }
}
