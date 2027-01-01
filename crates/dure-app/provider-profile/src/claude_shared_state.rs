//! Reviewed field projection for Claude's mixed identity/state document.
//!
//! `.claude.json` is replace-written and contains both OAuth identity and
//! shareable MCP/trust state. This module flattens only reviewed fields into
//! one key/value authority; every unreviewed field stays in its source file.
//!
//! Whoever writes one takes Dure's own lock first and then Claude's on the file
//! ([`ClaudeFileLock`]). Claude reads the file again under its lock before it
//! writes, so a write under the same lock is never undone by an older copy. A
//! round with nothing to write takes none of Claude's locks: making one changes
//! the folder that a running provider watches.
//!
//! An account whose file can't be locked in time or read is left out of the
//! round and of the manifest's `sources`. What it last shared is kept in a file
//! of its own ([`records::LEFT_OUT_FILE`]), so that once it is back only what changed
//! there since counts, and not what it missed. An older Dure doesn't read that
//! file and takes the account for a new one.
//!
//! On Windows a place that other accounts of the computer may change is left
//! out too, since a server in it starts a program. Only what Dure writes can be
//! held to that: Claude saves by a new file, which has the folder's access.

#[path = "claude_shared_state_records.rs"]
mod records;

use super::claude_file_lock::ClaudeFileLock;
use super::left_undone::{self, LeftUndone};
use super::{
    FaultInjection, FileGeneration, OverlayTransaction, ProfileLock, atomic_replace_regular_file,
    changeable_by_others, lock_profile, lock_profile_until,
    platform::{close_directory, judge_before_closing},
    require_owned_real_directory, typed_error,
};
use dure_private_files::{Entry, open_without_following};
use records::{
    LEFT_OUT_FILE, LeftOut, MANIFEST_FILE, left_out_value, manifest_value, read_left_out,
    read_manifest,
};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub(crate) const STATE_FILE: &str = ".claude.json";
const MAX_BYTES: u64 = 16 * 1024 * 1024;
const MAX_ATTEMPTS: usize = 3;
/// `<account root>/.overlay-locks/<LOCK_NAME>.lock`. The orchestration
/// integration installer (`cli/lib/orchestration-integration.mjs`) takes this
/// same flock around its read-modify-write of the default `.claude.json`.
const LOCK_NAME: &str = "claude-shared-state-v1";
/// How long a launch waits for all the locks of a round together.
const ROUND_WAIT: Duration = Duration::from_secs(2);
/// How long recording a folder as trusted waits, or taking that back. Longer,
/// as leaving it out costs the person Claude's folder question.
pub(crate) const TRUST_WAIT: Duration = Duration::from_secs(15);

/// Whether Claude starts in `workspace` without its folder question, read from
/// the person's prior answers without granting trust or rewriting its state.
///
/// Claude Code 2.1.354 accepts an answer for the folder or one above it, up to
/// the top of its checkout, and one for the repository's main folder, which
/// also covers every linked worktree. A folder above a repository covers only
/// folders outside any repository. An entry of `false` never made it ask. A
/// folder whose `.git` names a repository that does not name it back gets none
/// of that repository's trust.
pub(crate) fn workspace_trusted(config: &Path, workspace: &Path) -> Result<bool, String> {
    let source = read_source("unattended-launch".into(), config.to_path_buf())?;
    let workspace = dunce::canonicalize(workspace).map_err(|_| {
        error(
            "credential_shared_state_source_invalid",
            "workspace is unavailable",
        )
    })?;
    // Whatever `.git` is there, the folders above it are not its checkout's.
    let checkout = workspace.ancestors().find(|folder| {
        std::fs::symlink_metadata(folder.join(".git"))
            .map_or_else(|error| error.kind() != ErrorKind::NotFound, |_| true)
    });
    let accepted = |folder: &Path| {
        folder.to_str().is_some_and(|folder| {
            source.state.get(&SharedKey::ProjectField(
                project_key(folder),
                "hasTrustDialogAccepted".into(),
            )) == Some(&Value::Bool(true))
        })
    };
    Ok(workspace
        .ancestors()
        .take_while(|folder| checkout.is_none_or(|checkout| folder.starts_with(checkout)))
        .any(accepted)
        || checkout
            .and_then(dure_git_checkout::linked_worktree_repository)
            .is_some_and(|repository| accepted(&repository)))
}

/// The name Claude keeps `folder` under. On Windows it writes, and only finds,
/// `C:/Users/me/project`: an entry with backslashes changes nothing there.
pub(crate) fn project_key(folder: &str) -> String {
    let folder = crate::trust_file::folder_key(folder);
    if cfg!(windows) {
        folder.replace('\\', "/")
    } else {
        folder.into()
    }
}

/// Records `folder`, which the person chose as a project, as trusted, and says
/// whether it wrote. Nothing is written where Claude would not ask.
pub(crate) fn trust_folder(state: &Path, folder: &str) -> Result<bool, String> {
    trust_folder_until(state, folder, Instant::now() + TRUST_WAIT)
}

/// [`trust_folder`] for a caller with several files and one wait for them all.
pub(crate) fn trust_folder_until(
    state: &Path,
    folder: &str,
    deadline: Instant,
) -> Result<bool, String> {
    let folder = crate::trust_file::folder_key(folder);
    if workspace_trusted(state, Path::new(folder))? {
        return Ok(false);
    }
    edit(state, deadline, |document| {
        let document = document
            .as_object_mut()
            .ok_or("Claude settings are not an object")?;
        // Refuses a document whose projects are of another shape.
        extract(document)?;
        object_at(object_at(document, "projects"), &project_key(folder))
            .insert("hasTrustDialogAccepted".into(), Value::Bool(true));
        Ok(true)
    })
}

/// Changes Claude's own file under Claude's lock, as [`TrustFile::edit`] does.
///
/// [`TrustFile::edit`]: crate::trust_file::TrustFile::edit
fn edit(
    state: &Path,
    deadline: Instant,
    change: impl FnOnce(&mut Value) -> Result<bool, String>,
) -> Result<bool, String> {
    if !state.try_exists().map_err(|error| error.to_string())? {
        return Ok(false);
    }
    let file = settings_file(state);
    #[cfg(unix)]
    let _folder = file.lock(deadline.saturating_duration_since(Instant::now()))?;
    // On Windows the directory lock below already serializes every writer
    // of this file. Check the parent without leaving a lock file in the home.
    #[cfg(windows)]
    file.owned_folder()?;
    let _claude = ClaudeFileLock::take(state, deadline)?;
    // The new file is private there. One that somebody else may have written
    // would pass for the person's own from then on, and be shared.
    #[cfg(windows)]
    only_the_users(read_source("folder-answer".into(), state.into())?)?;
    file.edit_locked(|| {}, change)
}

pub(crate) fn settings_file(path: &Path) -> crate::trust_file::TrustFile<'_> {
    crate::trust_file::TrustFile {
        path,
        name: "Claude settings",
        max_bytes: MAX_BYTES,
        takes_entries: crate::trust_file::is_json,
    }
}

/// Whether `state` holds an answer that trusts exactly `folder`.
pub(crate) fn lists_folder(state: &Path, folder: &str) -> Result<bool, String> {
    let source = read_source("folder-answer".into(), state.to_path_buf())?;
    let answer = SharedKey::ProjectField(project_key(folder), "hasTrustDialogAccepted".into());
    Ok(source.state.get(&answer) == Some(&Value::Bool(true)))
}

/// Takes out the answer for exactly `folder` and leaves everything else Claude
/// keeps about it. The other accounts drop it when their state next converges.
pub(crate) fn untrust_folder(state: &Path, folder: &str) -> Result<bool, String> {
    let folder = &project_key(folder);
    edit(state, Instant::now() + TRUST_WAIT, |document| {
        Ok(document
            .get_mut("projects")
            .and_then(|projects| projects.get_mut(folder))
            .and_then(Value::as_object_mut)
            .and_then(|project| project.remove("hasTrustDialogAccepted"))
            .is_some())
    })
}

const PROJECT_FIELDS: &[&str] = &[
    "disabledMcpjsonServers",
    "enabledMcpjsonServers",
    "hasClaudeMdExternalIncludesApproved",
    "hasClaudeMdExternalIncludesWarningShown",
    "hasTrustDialogAccepted",
];

#[derive(Clone, Eq, Ord, PartialEq, PartialOrd)]
enum SharedKey {
    UserMcp(String),
    ProjectMcp(String, String),
    ProjectField(String, String),
}

type SharedState = BTreeMap<SharedKey, Value>;

/// One `.claude.json` that is shared: the home's or an account's.
struct Place {
    id: String,
    path: PathBuf,
}

/// A place this round may read and write, until this is dropped.
struct HeldPlace {
    place: Place,
    lock: ClaudeFileLock,
}

struct Source {
    id: String,
    path: PathBuf,
    document: Map<String, Value>,
    state: SharedState,
    version: Option<FileGeneration>,
}

/// What a round has to write, the manifest last.
struct Plan {
    writes: Vec<WritePlan>,
    manifest: Option<FileGeneration>,
}

struct WritePlan {
    path: PathBuf,
    bytes: Vec<u8>,
    expected: Option<FileGeneration>,
}

fn error(code: &str, detail: &str) -> String {
    typed_error(code, format!("Claude shared state {detail}"))
}

fn mcp_entries(value: &Value, field: &str) -> Result<BTreeMap<String, Value>, String> {
    let object = value.as_object().ok_or_else(|| {
        error(
            "credential_shared_state_source_invalid",
            &format!("has invalid {field}"),
        )
    })?;
    if object.values().any(|definition| !definition.is_object()) {
        return Err(error(
            "credential_shared_state_source_invalid",
            &format!("has invalid {field}"),
        ));
    }
    Ok(object
        .iter()
        .map(|(name, definition)| (name.clone(), definition.clone()))
        .collect())
}

fn project_field(value: &Value, field: &str) -> Result<Value, String> {
    let valid = match field {
        "disabledMcpjsonServers" | "enabledMcpjsonServers" => value
            .as_array()
            .is_some_and(|values| values.iter().all(Value::is_string)),
        _ => value.is_boolean(),
    };
    if !valid {
        return Err(error(
            "credential_shared_state_source_invalid",
            &format!("has invalid projects.*.{field}"),
        ));
    }
    if let Some(values) = value.as_array() {
        let sorted: BTreeSet<&str> = values.iter().filter_map(Value::as_str).collect();
        return Ok(Value::Array(
            sorted.into_iter().map(|value| json!(value)).collect(),
        ));
    }
    Ok(value.clone())
}

fn extract(document: &Map<String, Value>) -> Result<SharedState, String> {
    let mut state = SharedState::new();
    if let Some(value) = document.get("mcpServers") {
        for (name, definition) in mcp_entries(value, "mcpServers")? {
            state.insert(SharedKey::UserMcp(name), definition);
        }
    }
    let Some(projects) = document.get("projects") else {
        return Ok(state);
    };
    let projects = projects.as_object().ok_or_else(|| {
        error(
            "credential_shared_state_source_invalid",
            "has invalid projects",
        )
    })?;
    for (project, value) in projects {
        let project_document = value.as_object().ok_or_else(|| {
            error(
                "credential_shared_state_source_invalid",
                "has invalid projects.*",
            )
        })?;
        if let Some(value) = project_document.get("mcpServers") {
            for (name, definition) in mcp_entries(value, "projects.*.mcpServers")? {
                state.insert(SharedKey::ProjectMcp(project.clone(), name), definition);
            }
        }
        for field in PROJECT_FIELDS {
            if let Some(value) = project_document.get(*field) {
                state.insert(
                    SharedKey::ProjectField(project.clone(), (*field).into()),
                    project_field(value, field)?,
                );
            }
        }
    }
    Ok(state)
}

fn object_at<'a>(object: &'a mut Map<String, Value>, key: &str) -> &'a mut Map<String, Value> {
    if !object.get(key).is_some_and(Value::is_object) {
        object.insert(key.into(), Value::Object(Map::new()));
    }
    object.get_mut(key).and_then(Value::as_object_mut).unwrap()
}

fn apply(document: &mut Map<String, Value>, state: &SharedState) {
    document.remove("mcpServers");
    if let Some(projects) = document.get_mut("projects").and_then(Value::as_object_mut) {
        for value in projects.values_mut() {
            let Some(project_document) = value.as_object_mut() else {
                continue;
            };
            project_document.remove("mcpServers");
            for field in PROJECT_FIELDS {
                project_document.remove(*field);
            }
        }
    }

    for (key, value) in state {
        match key {
            SharedKey::UserMcp(name) => {
                object_at(document, "mcpServers").insert(name.clone(), value.clone());
            }
            SharedKey::ProjectMcp(project, name) => {
                let project_document = object_at(object_at(document, "projects"), project.as_str());
                object_at(project_document, "mcpServers").insert(name.clone(), value.clone());
            }
            SharedKey::ProjectField(project, field) => {
                object_at(object_at(document, "projects"), project.as_str())
                    .insert(field.clone(), value.clone());
            }
        }
    }
}

fn state_value(state: &SharedState) -> Value {
    let mut document = Map::new();
    apply(&mut document, state);
    Value::Object(document)
}

fn apply_delta(
    authority: &mut SharedState,
    baseline: &SharedState,
    candidate: &SharedState,
    known_source: bool,
) {
    let keys: BTreeSet<&SharedKey> = if known_source {
        baseline.keys().chain(candidate.keys()).collect()
    } else {
        candidate.keys().collect()
    };
    for key in keys {
        let before = baseline.get(key);
        let after = candidate.get(key);
        if before == after {
            continue;
        }
        match after {
            Some(value) => {
                authority.insert(key.clone(), value.clone());
            }
            None => {
                authority.remove(key);
            }
        }
    }
}

fn trusted_version(entry: &Entry, code: &str) -> Result<FileGeneration, String> {
    let metadata = entry.metadata();
    if !metadata.is_file() || entry.is_link() || !entry.is_this_accounts() || entry.links() != 1 {
        return Err(error(code, "storage is not a single-link owned file"));
    }
    if metadata.len() > MAX_BYTES {
        return Err(error(code, "storage exceeds the reviewed size limit"));
    }
    Ok(FileGeneration::of(entry))
}

fn read_file(path: &Path, code: &str) -> Result<Option<(Vec<u8>, FileGeneration)>, String> {
    match Entry::at(path) {
        Ok(metadata) => {
            trusted_version(&metadata, code)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(error(
                "credential_shared_state_io",
                &format!("inspection failed: {source}"),
            ));
        }
    }
    let file = open_without_following(path, OpenOptions::new().read(true)).map_err(|source| {
        error(
            "credential_shared_state_io",
            &format!("open failed: {source}"),
        )
    })?;
    let version = trusted_version(
        &Entry::of(&file).map_err(|source| {
            error(
                "credential_shared_state_io",
                &format!("opened-file inspection failed: {source}"),
            )
        })?,
        code,
    )?;
    let mut bytes = Vec::with_capacity(version.length as usize);
    (&file)
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| {
            error(
                "credential_shared_state_io",
                &format!("read failed: {source}"),
            )
        })?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(error(code, "storage exceeds the reviewed size limit"));
    }
    Ok(Some((bytes, version)))
}

fn read_source(id: String, path: PathBuf) -> Result<Source, String> {
    let read = read_file(&path, "credential_shared_state_source_untrusted")?;
    let (document, version) = match read {
        Some((bytes, version)) => {
            let value: Value = serde_json::from_slice(&bytes).map_err(|_| {
                error(
                    "credential_shared_state_source_invalid",
                    "source is not valid JSON",
                )
            })?;
            let document = value.as_object().cloned().ok_or_else(|| {
                error(
                    "credential_shared_state_source_invalid",
                    "source root is not an object",
                )
            })?;
            (document, Some(version))
        }
        None => (Map::new(), None),
    };
    let state = extract(&document)?;
    Ok(Source {
        id,
        path,
        document,
        state,
        version,
    })
}

/// The home's file and each account's, in the order their locks are taken. A
/// folder that is not a real one of the user's, or that others may change, is
/// left out.
fn places(
    home: &Path,
    account_root: &Path,
    current_profile: Option<&Path>,
    left_out: &mut Vec<String>,
) -> Result<Vec<Place>, String> {
    let mut places = vec![Place {
        id: "default".into(),
        path: home.join(STATE_FILE),
    }];
    let entries: Vec<_> = std::fs::read_dir(account_root)
        .map_err(|source| {
            error(
                "credential_shared_state_io",
                &format!("account discovery failed: {source}"),
            )
        })?
        .collect::<Result<_, _>>()
        .map_err(|source| {
            error(
                "credential_shared_state_io",
                &format!("account discovery entry failed: {source}"),
            )
        })?;
    let mut found_current = current_profile.is_none();
    for entry in entries {
        let Some(id) = entry.file_name().to_str().map(ToOwned::to_owned) else {
            continue;
        };
        if !id.starts_with("claude-") {
            continue;
        }
        let path = entry.path();
        if let Err(error) = require_owned_real_directory(&path, "profile")
            .and_then(|_| judge_before_closing(&path))
            .and_then(|()| close_directory(&path, "profile directory"))
        {
            left_out.push(error);
            continue;
        }
        found_current |= current_profile == Some(path.as_path());
        places.push(Place {
            id,
            path: path.join(STATE_FILE),
        });
    }
    if !found_current {
        return Err(error(
            "credential_directory_untrusted",
            "current profile disappeared during discovery",
        ));
    }
    places.sort_by(|left, right| left.path.cmp(&right.path));
    Ok(places)
}

/// Takes Claude's lock on each file. One whose lock is not free by `deadline` is
/// left out and stays as it is.
fn hold(places: Vec<Place>, deadline: Instant, left_out: &mut Vec<String>) -> Vec<HeldPlace> {
    places
        .into_iter()
        .filter_map(|place| {
            ClaudeFileLock::take(&place.path, deadline)
                .map(|lock| HeldPlace { place, lock })
                .map_err(|error| left_out.push(error))
                .ok()
        })
        .collect()
}

/// Reads the file of each entry. One that can't be read or is not the user's own
/// is left out: its entry goes, and with it the lock it may hold.
fn read_sources<T>(
    entries: &mut Vec<T>,
    place: impl Fn(&T) -> &Place,
    left_out: &mut Vec<String>,
) -> Vec<Source> {
    let mut sources = Vec::new();
    entries.retain(|entry| {
        let place = place(entry);
        match read_source(place.id.clone(), place.path.clone()).and_then(only_the_users) {
            Ok(source) => {
                sources.push(source);
                true
            }
            Err(error) => {
                left_out.push(error);
                false
            }
        }
    });
    sources
}

/// Servers that a file names start in every account, so nobody else may write it.
fn only_the_users(source: Source) -> Result<Source, String> {
    if source
        .version
        .is_some_and(FileGeneration::others_may_change)
    {
        let folder = source.path.parent().and_then(Path::file_name);
        let folder = folder.unwrap_or_default().to_string_lossy();
        return Err(changeable_by_others(&format!("{STATE_FILE} in {folder}")));
    }
    Ok(source)
}

fn version(path: &Path, code: &str) -> Result<Option<FileGeneration>, String> {
    match Entry::at(path) {
        Ok(metadata) => trusted_version(&metadata, code).map(Some),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(error(
            "credential_shared_state_io",
            &format!("reinspection failed: {source}"),
        )),
    }
}

fn unchanged(path: &Path, expected: Option<FileGeneration>, code: &str) -> Result<(), String> {
    if version(path, code)? == expected {
        return Ok(());
    }
    Err(error(
        "credential_shared_state_retry",
        "changed during convergence",
    ))
}

fn pretty(value: &Value) -> Result<Vec<u8>, String> {
    let mut bytes = serde_json::to_vec_pretty(value)
        .map_err(|_| error("credential_shared_state_io", "serialization failed"))?;
    bytes.push(b'\n');
    Ok(bytes)
}

/// Whether Claude started the file of `source` after `record`, by the time it
/// writes into each file it starts. None if that can't be told.
fn started_after(source: &Source, record: Option<FileGeneration>) -> Option<bool> {
    let started = source.document.get("firstStartTime")?.as_str()?;
    let started = chrono::DateTime::parse_from_rfc3339(started).ok()?;
    if started > chrono::DateTime::<chrono::Utc>::from(std::time::SystemTime::now()) {
        return None;
    }
    let started = (
        started.timestamp(),
        i64::from(started.timestamp_subsec_nanos()),
    );
    Some(started > record?.order())
}

/// Whether the file of `source`, which last shared `before`, was made anew
/// since, as Claude does after a deleted or an unreadable one. What such a file
/// lacks was not removed by the person.
///
/// A file started after `record` is one. A file that took part in that record
/// (`known`) and was started before it is none. Otherwise only a file that lost
/// all of two or more entries is taken for one: a file can lack the time, and
/// the record of the accounts left out can be younger than such a file.
fn is_made_anew(
    source: &Source,
    before: &SharedState,
    record: Option<FileGeneration>,
    known: bool,
) -> bool {
    if source.version.is_none() || source.state == *before {
        return false;
    }
    match started_after(source, record) {
        Some(true) => true,
        Some(false) if known => false,
        _ => before.len() >= 2 && before.keys().all(|key| !source.state.contains_key(key)),
    }
}

/// What Claude writes into a new file before the person answered.
fn is_default(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(false) => true,
        Value::Array(values) => values.is_empty(),
        _ => false,
    }
}

/// Works out what sharing the `sources` has to write.
fn plan(account_root: &Path, sources: &[Source]) -> Result<Plan, String> {
    let (manifest, manifest_version) = read_manifest(account_root)?;
    let (left_out, left_out_version) = read_left_out(account_root)?;
    let baseline = manifest.authority;
    // What a source had when it last took part; none for a new one.
    let last_shared = |id: &String| {
        if manifest.sources.contains(id) {
            Some(&baseline)
        } else {
            left_out.get(id)
        }
    };
    // A file made anew has nothing the person removed there. It counts as a new
    // account's, and gets what the others have.
    let made_anew: BTreeSet<&String> = sources
        .iter()
        .filter(|source| {
            let known = manifest.sources.contains(&source.id);
            let record = if known {
                manifest_version
            } else {
                left_out_version
            };
            last_shared(&source.id)
                .is_some_and(|before| is_made_anew(source, before, record, known))
        })
        .map(|source| &source.id)
        .collect();
    let last_shared = |id: &String| last_shared(id).filter(|_| !made_anew.contains(id));
    let mut authority = baseline.clone();
    let mut changed: Vec<_> = sources
        .iter()
        .filter(|source| source.version.is_some())
        .filter(|source| match last_shared(&source.id) {
            Some(before) => source.state != *before,
            None => !source.state.is_empty(),
        })
        .collect();
    changed.sort_by(|left, right| {
        left.version
            .map(FileGeneration::order)
            .cmp(&right.version.map(FileGeneration::order))
            .then_with(|| left.id.cmp(&right.id))
    });
    for source in changed {
        let before = last_shared(&source.id);
        if made_anew.contains(&source.id) {
            let answered = source.state.iter();
            let answered =
                answered.filter(|(key, value)| !(baseline.contains_key(*key) && is_default(value)));
            authority.extend(answered.map(|(key, value)| (key.clone(), value.clone())));
            continue;
        }
        apply_delta(
            &mut authority,
            before.unwrap_or(&baseline),
            &source.state,
            before.is_some(),
        );
    }
    if manifest_version.is_none() && authority.is_empty() {
        return Ok(Plan {
            writes: Vec::new(),
            manifest: None,
        });
    }

    // Without those left out: the next round would take what they didn't get
    // for removed there, and remove it everywhere.
    let source_ids: BTreeSet<String> = sources.iter().map(|source| source.id.clone()).collect();
    let mut writes = Vec::new();
    for source in sources {
        if source.state == authority {
            continue;
        }
        let mut document = source.document.clone();
        apply(&mut document, &authority);
        writes.push(WritePlan {
            path: source.path.clone(),
            bytes: pretty(&Value::Object(document))?,
            expected: source.version,
        });
    }
    // An account whose folder is gone is not left out; it left.
    let next_left_out: LeftOut = manifest
        .sources
        .iter()
        .chain(left_out.keys())
        .filter(|id| !source_ids.contains(*id))
        .filter(|id| *id == "default" || account_root.join(id).symlink_metadata().is_ok())
        .filter_map(|id| Some((id.clone(), last_shared(id)?.clone())))
        .collect();
    if next_left_out != left_out {
        writes.push(WritePlan {
            path: account_root.join(LEFT_OUT_FILE),
            bytes: pretty(&left_out_value(&next_left_out))?,
            expected: left_out_version,
        });
    }
    let next_manifest = manifest_value(&authority, &source_ids);
    let prior_manifest = manifest_value(&baseline, &manifest.sources);
    // Also once after each file Claude started: when the record is the younger
    // one, what the person removes from that file counts.
    let record_is_older = sources.iter().any(|source| {
        manifest.sources.contains(&source.id)
            && started_after(source, manifest_version) == Some(true)
    });
    if next_manifest != prior_manifest || !made_anew.is_empty() || record_is_older {
        writes.push(WritePlan {
            path: account_root.join(MANIFEST_FILE),
            bytes: pretty(&next_manifest)?,
            expected: manifest_version,
        });
    }
    Ok(Plan {
        writes,
        manifest: manifest_version,
    })
}

/// Shares what the `held` files hold. The caller gives their locks back after
/// this, when the transaction is committed or rolled back.
fn converge_once(
    account_root: &Path,
    held: &mut Vec<HeldPlace>,
    left_out: &mut Vec<String>,
    fail_after: Option<usize>,
) -> Result<(), String> {
    let sources = read_sources(held, |held| &held.place, left_out);
    let Plan { writes, manifest } = plan(account_root, &sources)?;
    for source in &sources {
        unchanged(
            &source.path,
            source.version,
            "credential_shared_state_source_untrusted",
        )?;
    }
    unchanged(
        &account_root.join(MANIFEST_FILE),
        manifest,
        "credential_shared_state_storage_untrusted",
    )?;

    let mut transaction = OverlayTransaction::default();
    let mut fault = FaultInjection::after(fail_after);
    for write in writes {
        let code = if write.path.ends_with(STATE_FILE) {
            "credential_shared_state_source_untrusted"
        } else {
            "credential_shared_state_storage_untrusted"
        };
        unchanged(&write.path, write.expected, code)?;
        atomic_replace_regular_file(
            &write.path,
            &mut transaction,
            &mut fault,
            |file| {
                file.write_all(&write.bytes).map_err(|source| {
                    error(
                        "credential_shared_state_io",
                        &format!("write failed: {source}"),
                    )
                })
            },
            || {
                // All of them: a rollback writes the earlier files again.
                for HeldPlace { lock, .. } in held.iter() {
                    lock.refresh()?;
                }
                unchanged(&write.path, write.expected, code)
            },
        )?;
    }
    transaction.commit()
}

fn report(left_out: &[String]) {
    for error in left_out {
        left_undone::report(LeftUndone::ClaudeSettings, error);
    }
}

/// Held by whoever writes the Claude state of the home or of an account.
pub(super) fn lock(account_root: &Path) -> Result<ProfileLock, String> {
    lock_profile(
        &require_owned_real_directory(account_root, "account root")?,
        LOCK_NAME,
    )
}

/// Shares the servers and answers of the home and of every account. An account
/// that is left out is reported and doesn't keep the others from sharing; an
/// error means that nothing was written.
pub(super) fn converge(
    home: &Path,
    account_root: &Path,
    current_profile: Option<&Path>,
    fail_after: Option<usize>,
) -> Result<(), String> {
    let account_root = require_owned_real_directory(account_root, "account root")?;
    close_directory(&account_root, "account root")?;
    let current_profile = current_profile
        .map(|path| {
            let profile = require_owned_real_directory(path, "current profile")?;
            if profile.parent() != Some(account_root.as_path())
                || !profile
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("claude-"))
            {
                return Err(error(
                    "credential_directory_untrusted",
                    "current profile is outside the Claude account root",
                ));
            }
            Ok(profile)
        })
        .transpose()?;
    let deadline = Instant::now() + ROUND_WAIT;
    let _lock = lock_profile_until(&account_root, LOCK_NAME, deadline)?;
    let mut left_out = Vec::new();
    let mut places = places(
        home,
        &account_root,
        current_profile.as_deref(),
        &mut left_out,
    )?;
    // Until Claude clears such a lock, every launch would find that account
    // missing and take the locks of all the others to add it.
    places.retain(|place| {
        ClaudeFileLock::left_behind(&place.path)
            .map(|error| left_out.push(error))
            .is_none()
    });
    // Claude replaces its file in one step, so this reads whole ones.
    let sources = read_sources(&mut places, |place| place, &mut left_out);
    if plan(&account_root, &sources)?.writes.is_empty() {
        report(&left_out);
        return Ok(());
    }
    let mut held = hold(places, deadline, &mut left_out);
    let mut retry = None;
    for _ in 0..MAX_ATTEMPTS {
        match converge_once(&account_root, &mut held, &mut left_out, fail_after) {
            Err(error) if error.starts_with("credential_shared_state_retry:") => {
                retry = Some(error);
            }
            result => {
                result?;
                report(&left_out);
                return Ok(());
            }
        }
    }
    Err(retry.unwrap_or_else(|| {
        error(
            "credential_shared_state_retry_exhausted",
            "kept changing during convergence",
        )
    }))
}

#[cfg(test)]
#[path = "claude_shared_state_tests.rs"]
mod tests;
