use dure_private_files::{Entry, FileId};
use dure_provider_profile::shared_project::{SHARED_ROOT, SharedProject};
use std::collections::BTreeSet;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::owner_write_access::{AccountDirectory, SystemAccounts, writable_only_by_owner};
use crate::reread::{self, ReadFailure};

pub(crate) const CATALOG_SCHEMA_VERSION: u16 = 2;
const LEGACY_CATALOG_SCHEMA_VERSION: u16 = 1;
const CATALOG_KIND: &str = "dure.backend_projects";
pub(crate) const MAX_CATALOG_BYTES: u64 = 128 * 1024;
const MAX_GIT_POINTER_BYTES: u64 = 4 * 1024;
const MAX_PROJECTS: usize = 128;
const MAX_PROJECT_ID_BYTES: usize = 64;
const MAX_DISPLAY_NAME_BYTES: usize = 256;
const MAX_PATH_BYTES: usize = 4_096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FileSnapshot {
    id: FileId,
    size: u64,
    written: (i64, i64),
    changed: (i64, i64),
}

impl FileSnapshot {
    pub(crate) fn from(entry: &Entry) -> Self {
        Self {
            id: entry.id(),
            size: entry.metadata().len(),
            written: entry.written(),
            changed: entry.changed(),
        }
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProjectCatalogSource {
    schema_version: u16,
    kind: String,
    projects: Vec<ProjectSource>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct ProjectSource {
    pub(crate) id: String,
    pub(crate) display_name: String,
    pub(crate) root: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) root_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) repository_id: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub(crate) struct ProjectProjection {
    pub(crate) id: String,
    pub(crate) display_name: String,
    pub(crate) root_id: String,
    pub(crate) repository_id: String,
}

#[derive(Clone, Debug)]
pub(crate) struct ProjectEntry {
    pub(crate) projection: ProjectProjection,
    root: PathBuf,
    shared_home: Option<PathBuf>,
}

#[derive(Clone, Debug)]
pub(crate) struct ProjectAuthority {
    projection: ProjectProjection,
    root: PathBuf,
    shared_home: Option<PathBuf>,
}

impl ProjectAuthority {
    /// An execution directory with the existing folder authority checks,
    /// without adding it to the registered-project catalog.
    pub(crate) fn for_folder(
        id: String,
        name: String,
        root: String,
        home: &Path,
    ) -> Result<Self, &'static str> {
        let entry = project_entry(
            ProjectSource {
                id,
                display_name: name,
                root,
                root_id: None,
                repository_id: None,
            },
            windows_home(home),
        )?;
        Ok(Self::from(&entry))
    }

    /// An agent-owned directory is allocated after its Run is admitted. Its
    /// execution identity is the immutable agent ID; point-of-use checks
    /// still require a canonical directory owned by the execution user.
    pub(crate) fn for_agent_folder(id: String, name: String, root: PathBuf) -> Self {
        let suffix = id
            .strip_prefix("agent-")
            .expect("an admitted agent identity");
        Self {
            projection: ProjectProjection {
                root_id: format!("root_{suffix}"),
                repository_id: format!("repo_{suffix}"),
                id,
                display_name: name,
            },
            root,
            shared_home: None,
        }
    }

    pub(crate) fn projection(&self) -> &ProjectProjection {
        &self.projection
    }

    pub(crate) fn root(&self) -> &Path {
        &self.root
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ProjectCatalog {
    pub(crate) projects: Vec<ProjectEntry>,
}

impl ProjectCatalog {
    pub(crate) fn projections(&self) -> Vec<ProjectProjection> {
        self.projects
            .iter()
            .map(|entry| entry.projection.clone())
            .collect()
    }

    pub(crate) fn projects(&self) -> impl Iterator<Item = ProjectAuthority> + '_ {
        self.projects.iter().map(ProjectAuthority::from)
    }

    pub(crate) fn project(&self, project_id: &str) -> Option<ProjectAuthority> {
        self.projects
            .iter()
            .find(|entry| entry.projection.id == project_id)
            .map(ProjectAuthority::from)
    }

    pub(crate) fn project_for_path(&self, project_path: &str) -> Option<ProjectAuthority> {
        if !valid_project_path(project_path) {
            return None;
        }
        let project_path = dunce::canonicalize(project_path).ok()?;
        if !project_path.is_dir() {
            return None;
        }
        self.projects
            .iter()
            .filter(|entry| project_path.starts_with(&entry.root))
            .max_by_key(|entry| entry.root.components().count())
            .map(ProjectAuthority::from)
    }
}

impl From<&ProjectEntry> for ProjectAuthority {
    fn from(entry: &ProjectEntry) -> Self {
        Self {
            projection: entry.projection.clone(),
            root: entry.root.clone(),
            shared_home: entry.shared_home.clone(),
        }
    }
}

fn safe_text(value: &str, maximum_bytes: usize) -> bool {
    !value.is_empty()
        && value.len() <= maximum_bytes
        && value.bytes().all(|byte| !byte.is_ascii_control())
}

pub(crate) fn valid_project_id(value: &str) -> bool {
    if !safe_text(value, MAX_PROJECT_ID_BYTES) {
        return false;
    }
    let bytes = value.as_bytes();
    (bytes.first().is_some_and(u8::is_ascii_lowercase)
        || bytes.first().is_some_and(u8::is_ascii_digit))
        && bytes
            .last()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && bytes.iter().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || matches!(byte, b'.' | b'_' | b'-')
        })
}

pub(crate) fn valid_project_path(value: &str) -> bool {
    safe_text(value, MAX_PATH_BYTES) && Path::new(value).is_absolute()
}

fn valid_project_display_name(value: &str) -> bool {
    safe_text(value, MAX_DISPLAY_NAME_BYTES)
}

fn owner_file_metadata(entry: &Entry, owner_only: bool) -> bool {
    let metadata = entry.metadata();
    metadata.is_file()
        && !entry.is_link()
        && entry.is_this_accounts()
        && metadata.len() > 0
        && if owner_only {
            crate::private_record::private_file(entry)
        } else {
            writable_only_by_owner(entry, &SystemAccounts)
        }
}

/// One bounded read of an owner file. Only this read tells a file that changed
/// while it looked ([`ReadFailure::Changed`]) apart from its other refusals.
fn read_bounded_file_snapshot_with_hook(
    path: &Path,
    maximum_bytes: u64,
    owner_only: bool,
    before_final_check: impl FnOnce(),
) -> Result<(Vec<u8>, FileSnapshot), ReadFailure> {
    const CHANGED: ReadFailure = ReadFailure::Changed("backend_projects_catalog_changed");
    const UNAVAILABLE: ReadFailure = ReadFailure::Refused("backend_projects_catalog_unavailable");
    const UNSAFE: ReadFailure = ReadFailure::Refused("backend_projects_catalog_unsafe");
    const TOO_LARGE: ReadFailure = ReadFailure::Refused("backend_projects_catalog_too_large");
    let before = Entry::at(path).map_err(|error| {
        if error.kind() == std::io::ErrorKind::NotFound {
            ReadFailure::Refused("backend_projects_catalog_missing")
        } else {
            UNAVAILABLE
        }
    })?;
    if !owner_file_metadata(&before, owner_only) {
        return Err(UNSAFE);
    }
    if before.metadata().len() > maximum_bytes {
        return Err(TOO_LARGE);
    }
    // The portable Unix opener would also set O_NONBLOCK.
    #[cfg(unix)]
    let opened = {
        use std::os::unix::fs::OpenOptionsExt;
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
            .open(path)
    };
    #[cfg(windows)]
    let opened = dure_private_files::open_without_following(path, OpenOptions::new().read(true));
    let mut file = opened.map_err(|_| UNSAFE)?;
    let opened = Entry::of(&file).map_err(|_| UNAVAILABLE)?;
    if !owner_file_metadata(&opened, owner_only)
        || FileSnapshot::from(&before) != FileSnapshot::from(&opened)
    {
        return Err(CHANGED);
    }
    let mut source = Vec::with_capacity(opened.metadata().len() as usize);
    Read::by_ref(&mut file)
        .take(maximum_bytes + 1)
        .read_to_end(&mut source)
        .map_err(|_| UNAVAILABLE)?;
    if source.len() as u64 != opened.metadata().len() || source.len() as u64 > maximum_bytes {
        return Err(TOO_LARGE);
    }
    before_final_check();
    let after = Entry::of(&file).map_err(|_| UNAVAILABLE)?;
    let final_path = Entry::at(path).map_err(|_| CHANGED)?;
    #[cfg(windows)]
    if !owner_file_metadata(&after, owner_only) || !owner_file_metadata(&final_path, owner_only) {
        return Err(CHANGED);
    }
    let snapshot = FileSnapshot::from(&after);
    if FileSnapshot::from(&opened) != snapshot || snapshot != FileSnapshot::from(&final_path) {
        return Err(CHANGED);
    }
    Ok((source, snapshot))
}

pub(crate) fn read_bounded_file_with_hook(
    path: &Path,
    maximum_bytes: u64,
    owner_only: bool,
    before_final_check: impl FnOnce(),
) -> Result<Vec<u8>, &'static str> {
    read_bounded_file_snapshot_with_hook(path, maximum_bytes, owner_only, before_final_check)
        .map(|(source, _)| source)
        .map_err(ReadFailure::code)
}

fn read_bounded_file(
    path: &Path,
    maximum_bytes: u64,
    owner_only: bool,
) -> Result<Vec<u8>, &'static str> {
    read_bounded_file_with_hook(path, maximum_bytes, owner_only, || {})
}

fn owner_directory(entry: &Entry) -> bool {
    check_directory(
        entry.metadata().is_dir(),
        entry.is_link(),
        entry.is_this_accounts(),
    )
    .is_ok()
}

/// Whether `folder` is the user's own and nobody else can write to it.
pub(crate) fn only_the_user_writes(folder: &Path, accounts: &impl AccountDirectory) -> bool {
    owner_directory_snapshot_in(folder, accounts).is_ok()
}

// Agent-owned folders and the strict provider checks never receive a home.
pub(crate) fn windows_home(home: &Path) -> Option<&Path> {
    cfg!(windows).then_some(home)
}

fn project_snapshot(path: &Path, home: Option<&Path>) -> Result<FileSnapshot, &'static str> {
    project_snapshot_in(path, home, |entry| {
        writable_only_by_owner(entry, &SystemAccounts)
    })
}

pub(crate) fn owner_directory_snapshot_in(
    path: &Path,
    accounts: &impl AccountDirectory,
) -> Result<FileSnapshot, &'static str> {
    project_snapshot_in(path, None, |entry| writable_only_by_owner(entry, accounts))
}

pub(crate) fn check_directory(
    directory: bool,
    link: bool,
    owned: bool,
) -> Result<(), &'static str> {
    (directory && !link && owned)
        .then_some(())
        .ok_or("backend_project_root_unsafe")
}

pub(crate) fn project_snapshot_in(
    path: &Path,
    home: Option<&Path>,
    owner_writes_alone: impl FnOnce(&Entry) -> bool,
) -> Result<FileSnapshot, &'static str> {
    let entry = Entry::at(path).map_err(|_| "backend_project_root_unavailable")?;
    if !owner_directory(&entry) {
        return Err("backend_project_root_unsafe");
    }
    if !owner_writes_alone(&entry) {
        let home = home.ok_or(SHARED_ROOT)?;
        // First, because Claude keeps its worktrees in the project's `.claude`,
        // a name that is refused for a project of its own.
        if approved_repository(home, path).is_none() {
            let project = SharedProject::observe(home, path)?;
            if project.id() != entry.id() {
                return Err("backend_project_root_changed");
            }
            if !project.allowed(home) {
                return Err(SHARED_ROOT);
            }
        }
    }
    Ok(FileSnapshot::from(&entry))
}

/// A worktree must be inside this project and its Git record must point
/// back to it. Neither a path prefix nor a .git pointer alone is enough.
/// The accepted project is neither in Dure's folder nor around it, nor in a
/// folder with sign-ins, so what lies inside it isn't either.
fn approved_repository(home: &Path, tree: &Path) -> Option<PathBuf> {
    let root = dure_git_checkout::linked_worktree_repository(tree)?;
    (tree.starts_with(&root)
        && tree != root
        && SharedProject::observe(home, &root).ok()?.allowed(home))
    .then_some(root)
}

fn stable_directory_identity(
    path: &Path,
    project: &Path,
    home: Option<&Path>,
    code: &'static str,
) -> Result<FileSnapshot, &'static str> {
    let before = Entry::at(path).map_err(|_| code)?;
    if !owner_directory(&before) {
        return Err(code);
    }
    // The catalog may identify this project's own .git, never an arbitrary
    // destination named by a shared pointer. Provider trust stays strict.
    if !writable_only_by_owner(&before, &SystemAccounts) {
        let home = home.ok_or(code)?;
        if path != project.join(".git")
            || !SharedProject::observe(home, project).is_ok_and(|root| root.allowed(home))
        {
            return Err(code);
        }
    }
    let canonical = dunce::canonicalize(path).map_err(|_| code)?;
    let after = Entry::at(&canonical).map_err(|_| code)?;
    if before.id() != after.id() {
        return Err(code);
    }
    Ok(FileSnapshot::from(&after))
}

fn parse_git_pointer(source: &[u8], parent: &Path) -> Result<PathBuf, &'static str> {
    let source = std::str::from_utf8(source).map_err(|_| "backend_project_repository_invalid")?;
    let line = source
        .strip_suffix('\n')
        .unwrap_or(source)
        .strip_prefix("gitdir: ")
        .ok_or("backend_project_repository_invalid")?;
    if !safe_text(line, MAX_PATH_BYTES) || line.contains('\n') || line.contains('\r') {
        return Err("backend_project_repository_invalid");
    }
    let path = Path::new(line);
    let resolved = if path.is_absolute() {
        path.to_path_buf()
    } else {
        parent.join(path)
    };
    dunce::canonicalize(resolved).map_err(|_| "backend_project_repository_unavailable")
}

fn git_directory(root: &Path) -> Result<PathBuf, &'static str> {
    let marker = root.join(".git");
    let metadata =
        fs::symlink_metadata(&marker).map_err(|_| "backend_project_repository_unavailable")?;
    if metadata.is_dir() && !metadata.file_type().is_symlink() {
        return dunce::canonicalize(marker).map_err(|_| "backend_project_repository_unavailable");
    }
    if !metadata.is_file() || metadata.file_type().is_symlink() {
        return Err("backend_project_repository_unsafe");
    }
    let source = read_bounded_file(&marker, MAX_GIT_POINTER_BYTES, false)
        .map_err(|_| "backend_project_repository_unsafe")?;
    parse_git_pointer(&source, root)
}

fn common_git_directory(git_directory: &Path) -> Result<PathBuf, &'static str> {
    let pointer = git_directory.join("commondir");
    match fs::symlink_metadata(&pointer) {
        Ok(metadata) if metadata.is_file() && !metadata.file_type().is_symlink() => {
            let source = read_bounded_file(&pointer, MAX_GIT_POINTER_BYTES, false)
                .map_err(|_| "backend_project_repository_unsafe")?;
            let source =
                std::str::from_utf8(&source).map_err(|_| "backend_project_repository_invalid")?;
            let relative = source.strip_suffix('\n').unwrap_or(source);
            if !safe_text(relative, MAX_PATH_BYTES)
                || relative.contains('\n')
                || relative.contains('\r')
            {
                return Err("backend_project_repository_invalid");
            }
            let path = Path::new(relative);
            dunce::canonicalize(if path.is_absolute() {
                path.to_path_buf()
            } else {
                git_directory.join(path)
            })
            .map_err(|_| "backend_project_repository_unavailable")
        }
        Ok(_) => Err("backend_project_repository_unsafe"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Ok(git_directory.to_path_buf())
        }
        Err(_) => Err("backend_project_repository_unavailable"),
    }
}

fn identity(prefix: &str, snapshot: FileSnapshot) -> String {
    let mut hash = Sha256::new();
    hash.update(prefix.as_bytes());
    hash.update([0]);
    hash.update(snapshot.id.volume.to_string().as_bytes());
    hash.update([0]);
    hash.update(snapshot.id.file.to_string().as_bytes());
    let digest = format!("{:x}", hash.finalize());
    format!("{prefix}_{}", &digest[..32])
}

fn valid_identity(value: &str, prefix: &str) -> bool {
    value.len() == prefix.len() + 1 + 32
        && value.starts_with(prefix)
        && value.as_bytes().get(prefix.len()) == Some(&b'_')
        && value[prefix.len() + 1..]
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() && !byte.is_ascii_uppercase())
}

/// The folder of the repository `root` is checked out from: for a linked
/// worktree, its main checkout's. None when `root` holds no checkout, or its
/// repository has no main checkout.
pub(crate) fn repository_folder(root: &Path) -> Option<PathBuf> {
    let common = common_git_directory(&git_directory(root).ok()?).ok()?;
    if common.file_name()? != ".git" {
        return None;
    }
    common.parent().map(Path::to_path_buf)
}

pub(crate) fn observed_repository_id(root: &Path, home: Option<&Path>) -> Option<String> {
    let main = home.and_then(|home| approved_repository(home, root));
    let project = main.as_deref().unwrap_or(root);
    let directory = git_directory(project).ok()?;
    let common = common_git_directory(&directory).ok()?;
    let snapshot = stable_directory_identity(
        &common,
        project,
        home,
        "backend_project_repository_unavailable",
    )
    .ok()?;
    Some(identity("repo", snapshot))
}

pub(crate) fn project_entry_with_hook(
    source: ProjectSource,
    home: Option<&Path>,
    before_root_recheck: impl FnOnce(),
) -> Result<ProjectEntry, &'static str> {
    if !valid_project_id(&source.id)
        || !valid_project_display_name(&source.display_name)
        || !safe_text(&source.root, MAX_PATH_BYTES)
    {
        return Err("backend_projects_catalog_invalid");
    }
    let root = PathBuf::from(&source.root);
    if !root.is_absolute() {
        return Err("backend_projects_catalog_invalid");
    }
    let root_before = project_snapshot(&root, home)?;
    if dunce::canonicalize(&root).map_err(|_| "backend_project_root_unavailable")? != root {
        return Err("backend_project_root_unsafe");
    }
    let repository_before = observed_repository_id(&root, home);
    before_root_recheck();
    let root_after = project_snapshot(&root, home).map_err(|_| "backend_project_root_changed")?;
    if root_before.id != root_after.id {
        return Err("backend_project_root_changed");
    }
    if dunce::canonicalize(&root).map_err(|_| "backend_project_root_changed")? != root {
        return Err("backend_project_root_changed");
    }
    let repository_after = observed_repository_id(&root, home);
    if repository_before != repository_after {
        return Err("backend_project_repository_changed");
    }
    let projection = ProjectProjection {
        id: source.id,
        display_name: source.display_name,
        root_id: identity("root", root_after),
        // This opaque catalog identity does not grant Git checkout authority.
        // Without readable Git metadata, scope it to the validated folder;
        // Git-specific operations still validate their own checkout capability.
        repository_id: repository_after.unwrap_or_else(|| identity("repo", root_after)),
    };
    if source
        .root_id
        .as_deref()
        .is_some_and(|expected| expected != projection.root_id)
    {
        return Err("backend_project_root_changed");
    }
    if source
        .repository_id
        .as_deref()
        .is_some_and(|expected| expected != projection.repository_id)
    {
        return Err("backend_project_repository_changed");
    }
    Ok(ProjectEntry {
        projection,
        root,
        shared_home: home.map(Path::to_owned),
    })
}

pub(crate) fn project_entry(
    source: ProjectSource,
    home: Option<&Path>,
) -> Result<ProjectEntry, &'static str> {
    project_entry_with_hook(source, home, || {})
}

/// Builds a catalog entry from its persisted form without touching the
/// filesystem. The stored identity pins are the last observation made at
/// registration time; they are allowed to drift (a device renumber changes
/// every device+inode hash while no directory moved), so loading must not
/// re-derive or re-compare them. Filesystem safety is enforced where the
/// root is actually used — `validate_project_root` — and pins converge on
/// the next registration replay.
fn project_entry_stored(
    source: ProjectSource,
    home: Option<&Path>,
) -> Result<ProjectEntry, &'static str> {
    if !valid_project_id(&source.id)
        || !valid_project_display_name(&source.display_name)
        || !safe_text(&source.root, MAX_PATH_BYTES)
    {
        return Err("backend_projects_catalog_invalid");
    }
    let root = PathBuf::from(&source.root);
    if !root.is_absolute() {
        return Err("backend_projects_catalog_invalid");
    }
    let (Some(root_id), Some(repository_id)) = (source.root_id, source.repository_id) else {
        return Err("backend_projects_catalog_invalid");
    };
    Ok(ProjectEntry {
        shared_home: home.map(Path::to_owned),
        projection: ProjectProjection {
            id: source.id,
            display_name: source.display_name,
            root_id,
            repository_id,
        },
        root,
    })
}

/// Point-of-use safety check for a resolved project root: it must still be
/// an owner-held, non-symlinked directory with any shared access approved
/// (see `owner_write_access`) and whose path is canonical. Run this
/// at destructive boundaries (agent spawn) instead of at catalog load, so a
/// single broken entry cannot take every other project down with it.
pub(crate) fn validate_project_root(project: &ProjectAuthority) -> Result<(), &'static str> {
    checked_project_snapshot(project).map(|_| ())
}

fn checked_project_snapshot(project: &ProjectAuthority) -> Result<FileSnapshot, &'static str> {
    let snapshot = project_snapshot(&project.root, project.shared_home.as_deref())?;
    if dunce::canonicalize(&project.root).map_err(|_| "backend_project_root_unavailable")?
        != project.root
    {
        return Err("backend_project_root_unsafe");
    }
    Ok(snapshot)
}

/// Fence a reviewed move against replacing the directory at the registered path.
/// Contents may change; only the owning filesystem object's identity is pinned.
pub(crate) fn observed_project_root_identity(
    project: &ProjectAuthority,
) -> Result<String, &'static str> {
    Ok(identity("root", checked_project_snapshot(project)?))
}

pub(crate) fn project_catalog(
    source: ProjectCatalogSource,
    home: Option<&Path>,
) -> Result<ProjectCatalog, &'static str> {
    if ![LEGACY_CATALOG_SCHEMA_VERSION, CATALOG_SCHEMA_VERSION].contains(&source.schema_version)
        || source.kind != CATALOG_KIND
        || source.projects.len() > MAX_PROJECTS
    {
        return Err("backend_projects_catalog_invalid");
    }
    let mut ids = BTreeSet::new();
    let mut roots = BTreeSet::new();
    let mut projects = Vec::with_capacity(source.projects.len());
    for project_source in source.projects {
        let identity_fields_valid = match source.schema_version {
            LEGACY_CATALOG_SCHEMA_VERSION => {
                project_source.root_id.is_none() && project_source.repository_id.is_none()
            }
            CATALOG_SCHEMA_VERSION => {
                project_source
                    .root_id
                    .as_deref()
                    .is_some_and(|value| valid_identity(value, "root"))
                    && project_source
                        .repository_id
                        .as_deref()
                        .is_some_and(|value| valid_identity(value, "repo"))
            }
            _ => false,
        };
        if !identity_fields_valid {
            return Err("backend_projects_catalog_invalid");
        }
        // Schema v2 entries carry their identity pins; loading them is pure
        // parsing. Legacy v1 entries have no pins yet, so their projection is
        // still derived from the filesystem until registration migrates them.
        let project = match source.schema_version {
            CATALOG_SCHEMA_VERSION => project_entry_stored(project_source, home)?,
            // A legacy entry can fail while adding a different folder.
            // Never let its refusal invite an answer for the selected one.
            _ => project_entry(project_source, home).map_err(|code| match code {
                SHARED_ROOT if home.is_some() => "backend_projects_catalog_unsafe",
                _ => code,
            })?,
        };
        if !ids.insert(project.projection.id.clone()) || !roots.insert(project.root.clone()) {
            return Err("backend_projects_catalog_duplicate");
        }
        projects.push(project);
    }
    projects.sort_by(|left, right| left.projection.id.cmp(&right.projection.id));
    Ok(ProjectCatalog { projects })
}

fn parse_project_catalog_with_schema(
    source: &[u8],
    path: &Path,
) -> Result<(ProjectCatalog, u16), &'static str> {
    let source: ProjectCatalogSource =
        serde_json::from_slice(source).map_err(|_| "backend_projects_catalog_invalid")?;
    let schema_version = source.schema_version;
    Ok((
        project_catalog(source, path.parent().and_then(windows_home))?,
        schema_version,
    ))
}

#[cfg(test)]
pub(crate) fn load_project_catalog(path: &Path) -> Result<ProjectCatalog, &'static str> {
    read_project_catalog(path).map_err(ReadFailure::code)
}

/// A home that has never registered a project has no catalog file yet. That is
/// the empty catalog, not a fault: readers answer "no projects" so a spawn
/// reaches `agent_spawn_project_not_found` and the on-demand registration
/// path, exactly as registration itself already treats a missing file. A
/// catalog replaced while it was read is [`ReadFailure::Changed`].
pub(crate) fn read_project_catalog(path: &Path) -> Result<ProjectCatalog, ReadFailure> {
    let subject = path.to_str().unwrap_or_default();
    match read_bounded_file_snapshot_with_hook(path, MAX_CATALOG_BYTES, true, || {
        reread::seam::between_looks_blocking(subject)
    }) {
        Ok((source, _)) => parse_project_catalog_with_schema(&source, path)
            .map(|(catalog, _)| catalog)
            .map_err(ReadFailure::Refused),
        Err(ReadFailure::Refused("backend_projects_catalog_missing")) => Ok(ProjectCatalog {
            projects: Vec::new(),
        }),
        Err(failure) => Err(failure),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum CatalogSnapshot {
    Missing,
    Present(FileSnapshot),
}

fn catalog_snapshot(path: &Path) -> Result<CatalogSnapshot, &'static str> {
    match Entry::at(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(CatalogSnapshot::Missing),
        Err(_) => Err("backend_projects_catalog_unavailable"),
        Ok(metadata) if !owner_file_metadata(&metadata, true) => {
            Err("backend_projects_catalog_unsafe")
        }
        Ok(metadata) if metadata.metadata().len() > MAX_CATALOG_BYTES => {
            Err("backend_projects_catalog_too_large")
        }
        Ok(metadata) => Ok(CatalogSnapshot::Present(FileSnapshot::from(&metadata))),
    }
}

fn assert_catalog_snapshot(path: &Path, expected: CatalogSnapshot) -> Result<(), &'static str> {
    if catalog_snapshot(path)? == expected {
        Ok(())
    } else {
        Err("backend_projects_catalog_changed")
    }
}

fn load_project_catalog_for_registration(
    path: &Path,
) -> Result<(ProjectCatalog, CatalogSnapshot, bool), &'static str> {
    match read_bounded_file_snapshot_with_hook(path, MAX_CATALOG_BYTES, true, || {}) {
        Ok((source, snapshot)) => {
            let (catalog, schema_version) = parse_project_catalog_with_schema(&source, path)?;
            Ok((
                catalog,
                CatalogSnapshot::Present(snapshot),
                schema_version == LEGACY_CATALOG_SCHEMA_VERSION,
            ))
        }
        Err(ReadFailure::Refused("backend_projects_catalog_missing")) => Ok((
            ProjectCatalog {
                projects: Vec::new(),
            },
            CatalogSnapshot::Missing,
            false,
        )),
        Err(failure) => Err(failure.code()),
    }
}

fn project_sources(catalog: &ProjectCatalog) -> Vec<ProjectSource> {
    catalog
        .projects
        .iter()
        .map(|entry| ProjectSource {
            id: entry.projection.id.clone(),
            display_name: entry.projection.display_name.clone(),
            root: entry.root.to_string_lossy().into_owned(),
            root_id: Some(entry.projection.root_id.clone()),
            repository_id: Some(entry.projection.repository_id.clone()),
        })
        .collect()
}

fn catalog_bytes(catalog: &ProjectCatalog) -> Result<Vec<u8>, &'static str> {
    let mut source = serde_json::to_vec(&ProjectCatalogSource {
        schema_version: CATALOG_SCHEMA_VERSION,
        kind: CATALOG_KIND.into(),
        projects: project_sources(catalog),
    })
    .map_err(|_| "backend_projects_catalog_invalid")?;
    source.push(b'\n');
    if source.len() as u64 > MAX_CATALOG_BYTES {
        return Err("backend_projects_catalog_too_large");
    }
    Ok(source)
}

fn catalog_parent(path: &Path) -> Result<&Path, &'static str> {
    let parent = path
        .parent()
        .ok_or("backend_projects_catalog_unavailable")?;
    let entry = Entry::kept_at(parent).map_err(|_| "backend_projects_catalog_unavailable")?;
    if !owner_directory(&entry) || !entry.only_owner_changes() {
        return Err("backend_projects_catalog_unsafe");
    }
    Ok(parent)
}

fn temporary_catalog_path(path: &Path) -> Result<PathBuf, &'static str> {
    let mut random = [0_u8; 16];
    getrandom::fill(&mut random).map_err(|_| "backend_projects_catalog_unavailable")?;
    let suffix = random
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    Ok(catalog_parent(path)?.join(format!(".backend-projects-{suffix}.tmp")))
}

fn publish_project_catalog(
    path: &Path,
    source: &[u8],
    expected: CatalogSnapshot,
) -> Result<(), &'static str> {
    let parent = catalog_parent(path)?;
    let temporary = temporary_catalog_path(path)?;
    let result = (|| {
        let mut file = crate::private_record::create_without_following(&temporary)
            .map_err(|_| "backend_projects_catalog_unavailable")?;
        file.write_all(source)
            .and_then(|()| file.sync_all())
            .map_err(|_| "backend_projects_catalog_unavailable")?;
        drop(file);
        assert_catalog_snapshot(path, expected)?;
        match expected {
            CatalogSnapshot::Missing => {
                #[cfg(unix)]
                let placed = fs::hard_link(&temporary, path);
                #[cfg(windows)]
                let placed = crate::private_record::place_new(&temporary, path);
                placed.map_err(|error| {
                    if error.kind() == std::io::ErrorKind::AlreadyExists {
                        "backend_projects_catalog_changed"
                    } else {
                        "backend_projects_catalog_unavailable"
                    }
                })?;
            }
            CatalogSnapshot::Present(_) => crate::private_record::replace(&temporary, path)
                .map_err(|_| "backend_projects_catalog_unavailable")?,
        }
        crate::private_record::sync_directory(parent)
            .map_err(|_| "backend_projects_catalog_unavailable")?;
        Ok(())
    })();
    let cleanup = match fs::remove_file(&temporary) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(_) => Err("backend_projects_catalog_unavailable"),
    };
    if result.is_ok() {
        cleanup?;
        crate::private_record::sync_directory(parent)
            .map_err(|_| "backend_projects_catalog_unavailable")?;
    }
    result
}

pub(crate) fn register_project_with_hook(
    path: &Path,
    id: String,
    display_name: String,
    root: String,
    before_publish: impl FnOnce(),
) -> Result<ProjectProjection, &'static str> {
    let requested_source = ProjectSource {
        id,
        display_name,
        root,
        root_id: None,
        repository_id: None,
    };
    let home = path.parent().and_then(windows_home);
    let requested = project_entry(requested_source.clone(), home).map_err(|code| {
        if code == "backend_projects_catalog_invalid" {
            "backend_project_registration_invalid"
        } else {
            code
        }
    })?;
    let (catalog, snapshot, migrate_legacy) = load_project_catalog_for_registration(path)?;
    // Replay identity is the durable mapping (id, root path, display name).
    // The identity pins are deliberately excluded: they drift whenever the
    // device number changes, and a replay is exactly the moment they converge
    // back to the current filesystem observation.
    let replay = if let Some(existing) = catalog
        .projects
        .iter()
        .find(|entry| entry.projection.id == requested.projection.id)
    {
        if existing.projection.display_name == requested.projection.display_name
            && existing.root == requested.root
        {
            true
        } else {
            return Err("backend_project_registration_conflict");
        }
    } else {
        false
    };
    let converge = replay
        && catalog.projects.iter().any(|entry| {
            entry.projection.id == requested.projection.id
                && entry.projection != requested.projection
        });
    if replay && !migrate_legacy && !converge {
        return Ok(requested.projection);
    }
    // Duplicate detection follows the root path: comparing pins would let the
    // same root register twice as soon as the stored pin went stale.
    if !replay
        && catalog
            .projects
            .iter()
            .any(|entry| entry.root == requested.root)
    {
        return Err("backend_project_registration_conflict");
    }
    if !replay && catalog.projects.len() >= MAX_PROJECTS {
        return Err("backend_projects_catalog_full");
    }

    let mut desired_sources = project_sources(&catalog);
    if replay {
        for source in &mut desired_sources {
            if source.id == requested.projection.id {
                source.root_id = Some(requested.projection.root_id.clone());
                source.repository_id = Some(requested.projection.repository_id.clone());
            }
        }
    } else {
        desired_sources.push(ProjectSource {
            id: requested.projection.id.clone(),
            display_name: requested.projection.display_name.clone(),
            root: requested.root.to_string_lossy().into_owned(),
            root_id: Some(requested.projection.root_id.clone()),
            repository_id: Some(requested.projection.repository_id.clone()),
        });
    }
    before_publish();
    assert_catalog_snapshot(path, snapshot)?;
    // The publish decision was made from the identity observed at the top of
    // this registration; re-observe the requested root right before writing
    // so a root or repository swapped mid-registration cannot be pinned.
    let reobserved = project_entry(requested_source, home)?;
    if reobserved.root != requested.root
        || reobserved.projection.root_id != requested.projection.root_id
    {
        return Err("backend_project_root_changed");
    }
    if reobserved.projection.repository_id != requested.projection.repository_id {
        return Err("backend_project_repository_changed");
    }
    let desired = project_catalog(
        ProjectCatalogSource {
            schema_version: CATALOG_SCHEMA_VERSION,
            kind: CATALOG_KIND.into(),
            projects: desired_sources,
        },
        home,
    )?;
    let validated = desired
        .projects
        .iter()
        .find(|entry| entry.projection.id == requested.projection.id)
        .ok_or("backend_project_registration_conflict")?;
    if validated.projection.root_id != requested.projection.root_id
        || validated.root != requested.root
    {
        return Err("backend_project_root_changed");
    }
    if validated.projection.repository_id != requested.projection.repository_id {
        return Err("backend_project_repository_changed");
    }
    if validated.projection.id != requested.projection.id
        || validated.projection.display_name != requested.projection.display_name
    {
        return Err("backend_project_registration_conflict");
    }
    publish_project_catalog(path, &catalog_bytes(&desired)?, snapshot)?;
    Ok(requested.projection)
}

pub(crate) fn register_project(
    path: &Path,
    id: String,
    display_name: String,
    root: String,
) -> Result<ProjectProjection, &'static str> {
    register_project_with_hook(path, id, display_name, root, || {})
}
