//! `hmux builds prune`: remove the installed Hmux builds nothing uses any more.
//!
//! The store is `<install root>/{versions/<build>, current, previous}`.
//! `scripts/install-hmux.sh` and the desktop app write it, each under
//! `<install root>/.mutation-lock`, and the installer runs this command while
//! it still holds that lock. A build stays while:
//! - `current` or `previous` names it;
//! - a session in Hmux's own listing names it: a live Host (Starting, Ready or
//!   Exited), a durable Ready receipt whose Host is gone (its rehost runs that
//!   build's hooks), or a Host whose liveness cannot be told;
//! - its folder is dated within the last hour: `scripts/install-hmux.sh`
//!   touches the folder of every build it installs or verifies, because
//!   another computer starts its sessions from its build right after its
//!   install (the desktop app does not date the folders it reuses);
//! - it is one of the `--retain` others with the newest folder dates, within
//!   the version and byte budgets.
//!
//! Every other build is renamed out of `versions/` and then deleted, so a
//! removal that stops halfway never leaves a broken tree under a build id the
//! installer would refuse to replace. Nothing is removed while any place the
//! census reads cannot be read (a damaged or newer record, a folder that fails
//! the private-storage checks, a root behind a link that does not resolve): it
//! may hold a newer build's session.

use clap::{Args, Subcommand};
use hmux_client::{
    LocalProcessGenerationStatus, LocalSessionCatalog, ProcessDescriptor,
    probe_local_process_generation,
};
use hmux_host::local_discovery::{DiscoveryManifest, SessionRecord};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub(crate) const CAPABILITY: &str = "installed_build_prune_v1";

const MUTATION_LOCK: &str = ".mutation-lock";
const REMOVAL_PREFIX: &str = ".remove.";
const MAX_VERSION_TREE_ENTRIES: usize = 4_096;
const RECENT_INSTALL: Duration = Duration::from_secs(60 * 60);
const DEFAULT_RETAIN: usize = 2;
const DEFAULT_MAX_VERSIONS: usize = 32;
const DEFAULT_MAX_BYTES: u64 = 512 * 1024 * 1024;

#[derive(Debug, Subcommand)]
pub(crate) enum BuildsCommand {
    /// Preview, or with --apply remove, the installed builds nothing keeps.
    Prune(PruneArgs),
}

#[derive(Args, Debug)]
pub(crate) struct PruneArgs {
    /// Remove the builds the preview lists. Without it nothing changes.
    #[arg(long)]
    apply: bool,

    /// The Hmux store. Defaults to $HMUX_INSTALL_ROOT, then ~/.local/share/hmux.
    #[arg(long, value_name = "PATH")]
    install_root: Option<PathBuf>,

    /// Do not take <install root>/.mutation-lock: the caller holds it, as the
    /// installer does while it runs this. Only checked to exist.
    #[arg(long, requires = "apply")]
    lock_held: bool,

    /// How many otherwise unused builds stay, newest folder date first. Every
    /// install refreshes the date of the build it installs or verifies.
    #[arg(long, value_name = "N", default_value_t = DEFAULT_RETAIN)]
    retain: usize,

    /// The retained builds never bring the kept builds above this count.
    #[arg(long, value_name = "N", default_value_t = DEFAULT_MAX_VERSIONS)]
    max_versions: usize,

    /// The retained builds never bring the kept builds above this size.
    #[arg(long, value_name = "BYTES", default_value_t = DEFAULT_MAX_BYTES)]
    max_bytes: u64,
}

pub(crate) fn execute(
    command: BuildsCommand,
    catalog: &LocalSessionCatalog,
    json: bool,
) -> Result<(), Box<dyn Error>> {
    let BuildsCommand::Prune(args) = command;
    let policy = Policy {
        retain: args.retain,
        max_versions: args.max_versions,
        max_bytes: args.max_bytes,
        recent_install: RECENT_INSTALL,
    };
    let discovery_roots: Vec<&Path> = catalog.discovery_paths().collect();
    let Some(store) = Store::open(&install_root(args.install_root)?)? else {
        // No store: nothing is installed, so there is nothing to prune.
        return print_report(&Report::empty(&policy, discovery_roots, args.apply), json);
    };
    let census = || session_keeps(catalog);
    let (plan, removed) = if args.apply {
        let _lock = if args.lock_held {
            store.require_held_lock()?;
            None
        } else {
            Some(MutationLock::acquire(&store)?)
        };
        store.finish_interrupted_removals();
        let plan = plan_prune(&store, &census()?, &policy, SystemTime::now())?;
        let removed = remove_unused(&store, &plan, census)?;
        (plan, Some(removed))
    } else {
        (
            plan_prune(&store, &census()?, &policy, SystemTime::now())?,
            None,
        )
    };
    print_report(
        &Report::new(&store.root, &policy, discovery_roots, &plan, removed),
        json,
    )
}

fn print_report(report: &Report<'_>, json: bool) -> Result<(), Box<dyn Error>> {
    if json {
        cli_println!("{}", serde_json::to_string_pretty(report)?)?;
    } else {
        for line in report.human_lines() {
            cli_println!("{line}")?;
        }
    }
    Ok(())
}

fn install_root(configured: Option<PathBuf>) -> Result<PathBuf, PruneError> {
    if let Some(root) = configured {
        return Ok(root);
    }
    if let Some(root) = std::env::var_os("HMUX_INSTALL_ROOT").filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(root));
    }
    dirs::home_dir()
        .map(|home| home.join(".local/share/hmux"))
        .ok_or_else(|| PruneError::new("HMUX_INSTALL_ROOT or a home directory is required"))
}

#[derive(Debug)]
struct PruneError(String);

impl PruneError {
    fn new(message: impl Into<String>) -> Self {
        Self(message.into())
    }

    fn io(action: &str, path: &Path, error: io::Error) -> Self {
        Self(format!("cannot {action} {}: {error}", path.display()))
    }
}

impl fmt::Display for PruneError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl Error for PruneError {}

/// The rule `scripts/install-hmux.sh` and the desktop app name builds by.
fn safe_build_id(value: &str) -> bool {
    value.len() <= 128
        && value
            .bytes()
            .next()
            .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'-'))
}

/// Why a build stays, in the order a person reads them.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "snake_case")]
enum Keep {
    Current,
    Previous,
    LiveHost,
    DurableReadyReceipt,
    ProcessLivenessIndeterminate,
    RecentInstall,
    Retention,
}

impl Keep {
    fn label(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::Previous => "previous",
            Self::LiveHost => "a live Host",
            Self::DurableReadyReceipt => "a Ready session",
            Self::ProcessLivenessIndeterminate => "a Host that cannot be checked",
            Self::RecentInstall => "installed within the hour",
            Self::Retention => "retained",
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum HostProcess {
    Live,
    Absent,
    Unknown,
}

/// The builds sessions keep, from one census.
#[derive(Debug, Default)]
struct SessionKeeps(BTreeMap<String, BTreeSet<Keep>>);

impl SessionKeeps {
    fn observe(
        &mut self,
        build_id: &str,
        ready: bool,
        host: HostProcess,
    ) -> Result<(), PruneError> {
        if !ready && host == HostProcess::Absent {
            return Ok(());
        }
        if !safe_build_id(build_id) {
            return Err(PruneError::new(format!(
                "a session names a build id that is not safe: {build_id:?}"
            )));
        }
        let reasons = self.0.entry(build_id.to_owned()).or_default();
        if ready {
            reasons.insert(Keep::DurableReadyReceipt);
        }
        match host {
            HostProcess::Live => {
                reasons.insert(Keep::LiveHost);
            }
            HostProcess::Unknown => {
                reasons.insert(Keep::ProcessLivenessIndeterminate);
            }
            HostProcess::Absent => {}
        }
        Ok(())
    }

    fn keeps(&self, build_id: &str) -> bool {
        self.0.contains_key(build_id)
    }
}

fn session_keeps(catalog: &LocalSessionCatalog) -> Result<SessionKeeps, Box<dyn Error>> {
    let mut keeps = SessionKeeps::default();
    let mut unreadable = Vec::new();
    let mut refused = None;
    catalog.visit_session_records(|record| {
        let manifest = match &record {
            SessionRecord::Session(session) => &session.manifest,
            SessionRecord::Misplaced { manifest, .. } => manifest.as_ref(),
            SessionRecord::Unreadable(path) => {
                unreadable.push(path.clone());
                return;
            }
        };
        if refused.is_some() {
            return;
        }
        let common = manifest.common();
        let ready = matches!(manifest, DiscoveryManifest::Ready(_));
        let host = host_process(&ProcessDescriptor {
            process_id: common.host_process.process_id,
            start_marker: common.host_process.start_marker.clone(),
        });
        if let Err(error) = keeps.observe(&common.host_build_version, ready, host) {
            refused = Some(error);
        }
    })?;
    if let Some(error) = refused {
        return Err(error.into());
    }
    if let Some(first) = unreadable.first() {
        return Err(PruneError::new(format!(
            "{} session record(s) cannot be read, so the builds they use are unknown and nothing more was removed (first: {})",
            unreadable.len(),
            first.display()
        ))
        .into());
    }
    Ok(keeps)
}

fn host_process(process: &ProcessDescriptor) -> HostProcess {
    match probe_local_process_generation(process) {
        Ok(LocalProcessGenerationStatus::Live) => HostProcess::Live,
        Ok(LocalProcessGenerationStatus::Absent) => HostProcess::Absent,
        Err(_) => HostProcess::Unknown,
    }
}

struct Store {
    root: PathBuf,
    versions: PathBuf,
}

#[derive(Debug)]
struct InstalledBuild {
    build_id: String,
    modified: SystemTime,
    bytes: u64,
}

impl Store {
    /// The store at `root`, or `None` when there is none.
    fn open(root: &Path) -> Result<Option<Self>, PruneError> {
        let root = match fs::canonicalize(root) {
            Ok(root) => root,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(PruneError::io("open the Hmux store", root, error)),
        };
        let versions = root.join("versions");
        Ok(Some(Self { root, versions }))
    }

    fn lock_path(&self) -> PathBuf {
        self.root.join(MUTATION_LOCK)
    }

    fn require_held_lock(&self) -> Result<(), PruneError> {
        let lock = self.lock_path();
        match fs::symlink_metadata(&lock) {
            Ok(metadata) if metadata.is_dir() => Ok(()),
            _ => Err(PruneError::new(format!(
                "--lock-held was given, but {} is not held",
                lock.display()
            ))),
        }
    }

    /// The versions directory, resolved, when it exists.
    fn versions_directory(&self) -> Result<Option<PathBuf>, PruneError> {
        match fs::symlink_metadata(&self.versions) {
            Ok(metadata) if metadata.file_type().is_symlink() || !metadata.is_dir() => Err(
                PruneError::new(format!("{} is not a directory", self.versions.display())),
            ),
            Ok(_) => fs::canonicalize(&self.versions)
                .map(Some)
                .map_err(|error| PruneError::io("resolve", &self.versions, error)),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(PruneError::io("inspect", &self.versions, error)),
        }
    }

    fn installed_builds(&self) -> Result<Vec<InstalledBuild>, PruneError> {
        if self.versions_directory()?.is_none() {
            return Ok(Vec::new());
        }
        let entries = fs::read_dir(&self.versions)
            .map_err(|error| PruneError::io("read", &self.versions, error))?;
        let mut builds = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|error| PruneError::io("read", &self.versions, error))?;
            let file_type = entry
                .file_type()
                .map_err(|error| PruneError::io("inspect", &entry.path(), error))?;
            if !file_type.is_dir() {
                continue;
            }
            let name = entry.file_name();
            let Some(build_id) = name.to_str().filter(|name| safe_build_id(name)) else {
                return Err(PruneError::new(format!(
                    "{} holds a folder that is not a build: {:?}",
                    self.versions.display(),
                    name
                )));
            };
            let path = entry.path();
            self.verify_install_metadata(build_id)?;
            let modified = fs::symlink_metadata(&path)
                .and_then(|metadata| metadata.modified())
                .map_err(|error| PruneError::io("inspect", &path, error))?;
            builds.push(InstalledBuild {
                build_id: build_id.to_owned(),
                modified,
                bytes: tree_bytes(&path)?,
            });
        }
        builds.sort_by(|left, right| left.build_id.cmp(&right.build_id));
        Ok(builds)
    }

    /// Refuse a build folder whose `install.json` does not name it.
    fn verify_install_metadata(&self, build_id: &str) -> Result<(), PruneError> {
        let path = self.versions.join(build_id).join("install.json");
        let text =
            fs::read_to_string(&path).map_err(|error| PruneError::io("read", &path, error))?;
        let metadata: serde_json::Value = serde_json::from_str(&text)
            .map_err(|error| PruneError::new(format!("cannot read {}: {error}", path.display())))?;
        if metadata
            .get("schemaVersion")
            .and_then(serde_json::Value::as_u64)
            != Some(1)
            || metadata.get("buildId").and_then(serde_json::Value::as_str) != Some(build_id)
        {
            return Err(PruneError::new(format!(
                "{} does not describe build {build_id}",
                path.display()
            )));
        }
        Ok(())
    }

    /// The build `current` or `previous` names. A link that names anything but
    /// one folder directly inside `versions/` stops the prune.
    fn linked_build(&self, name: &str) -> Result<Option<String>, PruneError> {
        let link = self.root.join(name);
        match fs::symlink_metadata(&link) {
            Ok(metadata) if metadata.file_type().is_symlink() => {}
            Ok(_) => {
                return Err(PruneError::new(format!(
                    "{} is not a symlink",
                    link.display()
                )));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(PruneError::io("inspect", &link, error)),
        }
        let resolved =
            fs::canonicalize(&link).map_err(|error| PruneError::io("resolve", &link, error))?;
        let versions = self.versions_directory()?;
        let build_id = resolved.file_name().and_then(|name| name.to_str());
        match build_id {
            Some(build_id)
                if versions.as_deref() == resolved.parent() && safe_build_id(build_id) =>
            {
                Ok(Some(build_id.to_owned()))
            }
            _ => Err(PruneError::new(format!(
                "{} names {}, which is not an installed build",
                link.display(),
                resolved.display()
            ))),
        }
    }

    /// Delete what an earlier prune took out of `versions/` but did not finish
    /// deleting. Only this command makes these folders, under the lock. This is
    /// best effort: they are no longer builds, so one that cannot be deleted
    /// now is tried again by the next prune and never stops this one.
    fn finish_interrupted_removals(&self) {
        let Ok(entries) = fs::read_dir(&self.root) else {
            return;
        };
        for entry in entries.flatten() {
            let is_removal = entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(REMOVAL_PREFIX));
            let is_directory = entry.file_type().is_ok_and(|kind| kind.is_dir());
            if is_removal && is_directory {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
}

/// The bytes of one installed tree. A tree with a symlink or more entries than
/// an install writes is not one the installer made, and stops the prune.
fn tree_bytes(directory: &Path) -> Result<u64, PruneError> {
    let mut bytes = 0_u64;
    let mut entries = 0_usize;
    let mut pending = vec![directory.to_path_buf()];
    while let Some(path) = pending.pop() {
        let metadata =
            fs::symlink_metadata(&path).map_err(|error| PruneError::io("inspect", &path, error))?;
        if metadata.file_type().is_symlink() {
            return Err(PruneError::new(format!(
                "an installed build holds a symlink: {}",
                path.display()
            )));
        }
        entries += 1;
        if entries > MAX_VERSION_TREE_ENTRIES {
            return Err(PruneError::new(format!(
                "an installed build holds more than {MAX_VERSION_TREE_ENTRIES} entries: {}",
                directory.display()
            )));
        }
        bytes = bytes.saturating_add(metadata.len());
        if metadata.is_dir() {
            for child in
                fs::read_dir(&path).map_err(|error| PruneError::io("read", &path, error))?
            {
                pending.push(
                    child
                        .map_err(|error| PruneError::io("read", &path, error))?
                        .path(),
                );
            }
        }
    }
    Ok(bytes)
}

struct Policy {
    retain: usize,
    max_versions: usize,
    max_bytes: u64,
    recent_install: Duration,
}

struct PlannedBuild {
    build_id: String,
    bytes: u64,
    keep: BTreeSet<Keep>,
}

struct Plan {
    current: Option<String>,
    previous: Option<String>,
    builds: Vec<PlannedBuild>,
    budget_unmet: bool,
}

impl Plan {
    fn removals(&self) -> impl Iterator<Item = &PlannedBuild> {
        self.builds.iter().filter(|build| build.keep.is_empty())
    }
}

fn plan_prune(
    store: &Store,
    sessions: &SessionKeeps,
    policy: &Policy,
    now: SystemTime,
) -> Result<Plan, PruneError> {
    let installed = store.installed_builds()?;
    let current = store.linked_build("current")?;
    let previous = store.linked_build("previous")?;
    let mut builds: Vec<PlannedBuild> = installed
        .iter()
        .map(|build| {
            let mut keep = BTreeSet::new();
            if current.as_deref() == Some(build.build_id.as_str()) {
                keep.insert(Keep::Current);
            }
            if previous.as_deref() == Some(build.build_id.as_str()) {
                keep.insert(Keep::Previous);
            }
            if let Some(reasons) = sessions.0.get(&build.build_id) {
                keep.extend(reasons);
            }
            // A folder dated ahead of this clock counts as just installed.
            let age = now.duration_since(build.modified).unwrap_or_default();
            if age < policy.recent_install {
                keep.insert(Keep::RecentInstall);
            }
            PlannedBuild {
                build_id: build.build_id.clone(),
                bytes: build.bytes,
                keep,
            }
        })
        .collect();

    let mut kept_versions = builds.iter().filter(|build| !build.keep.is_empty()).count();
    let mut kept_bytes: u64 = builds
        .iter()
        .filter(|build| !build.keep.is_empty())
        .map(|build| build.bytes)
        .sum();
    let mut unused: Vec<usize> = (0..builds.len())
        .filter(|&index| builds[index].keep.is_empty())
        .collect();
    unused.sort_by(|&left, &right| {
        installed[right]
            .modified
            .cmp(&installed[left].modified)
            .then_with(|| installed[left].build_id.cmp(&installed[right].build_id))
    });
    let mut retained = 0;
    for index in unused {
        if retained >= policy.retain {
            break;
        }
        let bytes = builds[index].bytes;
        if kept_versions + 1 > policy.max_versions
            || kept_bytes.saturating_add(bytes) > policy.max_bytes
        {
            continue;
        }
        builds[index].keep.insert(Keep::Retention);
        retained += 1;
        kept_versions += 1;
        kept_bytes = kept_bytes.saturating_add(bytes);
    }
    Ok(Plan {
        current,
        previous,
        builds,
        budget_unmet: kept_versions > policy.max_versions || kept_bytes > policy.max_bytes,
    })
}

/// Remove every build the plan keeps nothing for. One more census right before
/// the batch, and the links before each build, catch anything that started to
/// use one since the plan; such a build stays. A census per build would hold
/// the lock, which the desktop app does not wait for, far longer.
fn remove_unused(
    store: &Store,
    plan: &Plan,
    census: impl FnOnce() -> Result<SessionKeeps, Box<dyn Error>>,
) -> Result<Vec<String>, Box<dyn Error>> {
    let candidates: Vec<&str> = plan
        .removals()
        .map(|build| build.build_id.as_str())
        .collect();
    if candidates.is_empty() {
        return Ok(Vec::new());
    }
    let sessions = census()?;
    if store.versions_directory()?.is_none() {
        return Err(PruneError::new(format!("{} is gone", store.versions.display())).into());
    }
    let mut taken = Vec::new();
    let mut failure = None;
    for build_id in candidates {
        match take_out(store, &sessions, build_id) {
            Ok(Some(removal)) => taken.push((build_id, removal)),
            Ok(None) => {}
            Err(error) => {
                failure = Some(error);
                break;
            }
        }
    }
    // Out of `versions/` they are no longer builds. A folder that cannot be
    // deleted now is finished by the next prune.
    let removed = taken
        .into_iter()
        .map(|(build_id, removal)| {
            let _ = fs::remove_dir_all(removal);
            build_id.to_owned()
        })
        .collect();
    match failure {
        Some(error) => Err(error.into()),
        None => Ok(removed),
    }
}

/// Move one unused build out of `versions/`, or leave it when a link or a
/// session has started to use it.
fn take_out(
    store: &Store,
    sessions: &SessionKeeps,
    build_id: &str,
) -> Result<Option<PathBuf>, PruneError> {
    let current = store.linked_build("current")?;
    let previous = store.linked_build("previous")?;
    if current.as_deref() == Some(build_id)
        || previous.as_deref() == Some(build_id)
        || sessions.keeps(build_id)
    {
        return Ok(None);
    }
    let path = store.versions.join(build_id);
    let metadata =
        fs::symlink_metadata(&path).map_err(|error| PruneError::io("inspect", &path, error))?;
    if metadata.file_type().is_symlink() || !metadata.is_dir() {
        return Err(PruneError::new(format!(
            "{} is not a build folder",
            path.display()
        )));
    }
    store.verify_install_metadata(build_id)?;
    let removal = store.root.join(format!("{REMOVAL_PREFIX}{build_id}"));
    fs::rename(&path, &removal).map_err(|error| PruneError::io("move", &path, error))?;
    Ok(Some(removal))
}

struct MutationLock(PathBuf);

impl MutationLock {
    fn acquire(store: &Store) -> Result<Self, PruneError> {
        let path = store.lock_path();
        fs::create_dir(&path).map_err(|error| {
            PruneError::new(format!(
                "another Hmux install or prune holds {}: {error}",
                path.display()
            ))
        })?;
        Ok(Self(path))
    }
}

impl Drop for MutationLock {
    fn drop(&mut self) {
        let _ = fs::remove_dir(&self.0);
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct KeptBuild<'a> {
    build_id: &'a str,
    bytes: u64,
    reasons: Vec<Keep>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Removal<'a> {
    build_id: &'a str,
    bytes: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Report<'a> {
    schema_version: u8,
    mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    install_root: Option<&'a Path>,
    discovery_roots: Vec<&'a Path>,
    retain: usize,
    max_versions: usize,
    max_bytes: u64,
    current_build_id: Option<&'a str>,
    previous_build_id: Option<&'a str>,
    installed_versions: usize,
    installed_bytes: u64,
    kept: Vec<KeptBuild<'a>>,
    removals: Vec<Removal<'a>>,
    removal_bytes: u64,
    budget_unmet: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    removed: Option<Vec<String>>,
}

impl<'a> Report<'a> {
    fn empty(policy: &Policy, discovery_roots: Vec<&'a Path>, apply: bool) -> Self {
        static NOTHING: Plan = Plan {
            current: None,
            previous: None,
            builds: Vec::new(),
            budget_unmet: false,
        };
        Self::build(
            None,
            policy,
            discovery_roots,
            &NOTHING,
            apply.then(Vec::new),
        )
    }

    fn new(
        install_root: &'a Path,
        policy: &Policy,
        discovery_roots: Vec<&'a Path>,
        plan: &'a Plan,
        removed: Option<Vec<String>>,
    ) -> Self {
        Self::build(Some(install_root), policy, discovery_roots, plan, removed)
    }

    fn build(
        install_root: Option<&'a Path>,
        policy: &Policy,
        discovery_roots: Vec<&'a Path>,
        plan: &'a Plan,
        removed: Option<Vec<String>>,
    ) -> Self {
        let removals: Vec<Removal<'a>> = plan
            .removals()
            .map(|build| Removal {
                build_id: &build.build_id,
                bytes: build.bytes,
            })
            .collect();
        Self {
            schema_version: 1,
            mode: if removed.is_some() {
                "applied"
            } else {
                "dry_run"
            },
            install_root,
            discovery_roots,
            retain: policy.retain,
            max_versions: policy.max_versions,
            max_bytes: policy.max_bytes,
            current_build_id: plan.current.as_deref(),
            previous_build_id: plan.previous.as_deref(),
            installed_versions: plan.builds.len(),
            installed_bytes: plan.builds.iter().map(|build| build.bytes).sum(),
            kept: plan
                .builds
                .iter()
                .filter(|build| !build.keep.is_empty())
                .map(|build| KeptBuild {
                    build_id: &build.build_id,
                    bytes: build.bytes,
                    reasons: build.keep.iter().copied().collect(),
                })
                .collect(),
            removal_bytes: removals.iter().map(|removal| removal.bytes).sum(),
            removals,
            budget_unmet: plan.budget_unmet,
            removed,
        }
    }

    fn human_lines(&self) -> Vec<String> {
        let Some(install_root) = self.install_root else {
            return vec!["No Hmux store: nothing is installed.".into()];
        };
        if let Some(removed) = &self.removed {
            return vec![if removed.is_empty() {
                format!("No unused Hmux builds; {} kept.", self.kept.len())
            } else {
                format!(
                    "Removed {} unused Hmux build(s), {}: {}; {} kept.",
                    removed.len(),
                    human_bytes(self.removal_bytes),
                    removed.join(", "),
                    self.kept.len()
                )
            }];
        }
        let mut lines = vec![format!(
            "{} Hmux build(s) in {}, {}.",
            self.installed_versions,
            install_root.display(),
            human_bytes(self.installed_bytes)
        )];
        let roots: Vec<String> = self
            .discovery_roots
            .iter()
            .map(|root| root.display().to_string())
            .collect();
        lines.push(format!("Sessions read from {}.", roots.join(", ")));
        for build in &self.kept {
            let reasons: Vec<&str> = build.reasons.iter().map(|reason| reason.label()).collect();
            lines.push(format!(
                "  keep    {} ({})",
                build.build_id,
                reasons.join(", ")
            ));
        }
        for removal in &self.removals {
            lines.push(format!(
                "  unused  {} ({})",
                removal.build_id,
                human_bytes(removal.bytes)
            ));
        }
        if self.budget_unmet {
            lines.push("The kept builds alone exceed the budgets.".into());
        }
        lines.push(if self.removals.is_empty() {
            "Nothing to remove.".into()
        } else {
            format!(
                "Run with --apply to remove {} unused build(s), {}.",
                self.removals.len(),
                human_bytes(self.removal_bytes)
            )
        });
        lines
    }
}

fn human_bytes(bytes: u64) -> String {
    const MIB: u64 = 1024 * 1024;
    if bytes >= MIB {
        format!("{:.1} MiB", bytes as f64 / MIB as f64)
    } else {
        format!("{} KiB", bytes.div_ceil(1024))
    }
}

#[cfg(test)]
mod tests;
