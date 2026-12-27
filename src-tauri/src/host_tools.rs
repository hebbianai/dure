//! The programs Dure runs on an SSH Host, one set for each platform (#4117).
//!
//! A build from source carries the ones it staged. A release carries only
//! their list: `download.json` beside each platform's `install.json`, with the size
//! and SHA-256 of every program, written when the app was packaged. The
//! programs are then downloaded from the release that list names, when a Host
//! first needs them, and kept in the app's cache. A listed program
//! leaves here only as bytes that have the listed size and digest.

use crate::release_download::{download, Failure, Limits};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, TryLockError};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};

const RELEASES: &str = "https://github.com/hebbianai/dure/releases/download";
const DOWNLOAD_EVENT: &str = "dure://ssh/host-tools";
const MAX_LIST_BYTES: u64 = 16 * 1024;
const MAX_PROGRAM_BYTES: u64 = 256 * 1024 * 1024;
/// What an archive may have beyond its programs: tar's headers and padding.
const ARCHIVE_OVERHEAD: u64 = 64 * 1024;
const DOWNLOAD_WITHIN: Duration = Duration::from_secs(10 * 60);

#[derive(Clone, Copy, Debug)]
pub(crate) enum HostTool {
    #[cfg_attr(windows, allow(dead_code))]
    Hmux,
    #[cfg_attr(windows, allow(dead_code))]
    HmuxRuntime,
    CheckoutHelper,
}

impl HostTool {
    fn name(self) -> &'static str {
        match self {
            Self::Hmux => "hmux",
            Self::HmuxRuntime => "hmux-runtime",
            Self::CheckoutHelper => dure_session_runtime::host_command::HELPER_NAME,
        }
    }

    /// Where a build from source carries it.
    fn staged(self, resources: &Path, triple: &str) -> PathBuf {
        match self {
            Self::Hmux | Self::HmuxRuntime => {
                resources.join("hmux-remote").join(triple).join("bin")
            }
            Self::CheckoutHelper => resources.join("remote-git-checkout-helper").join(triple),
        }
        .join(self.name())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
struct Listed {
    size: u64,
    sha256: String,
}

impl Listed {
    /// The digest becomes part of a shell line on the Host.
    fn valid(&self) -> bool {
        (1..=MAX_PROGRAM_BYTES).contains(&self.size)
            && self.sha256.len() == 64
            && self
                .sha256
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    }

    fn is(&self, bytes: &[u8]) -> bool {
        bytes.len() as u64 == self.size && sha256_hex(bytes) == self.sha256
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct List {
    schema_version: u8,
    /// The release that has these programs. An update can replace the list while
    /// the app before it still runs, so the app's own version doesn't say it.
    version: String,
    files: BTreeMap<String, Listed>,
}

impl List {
    /// The version becomes part of an address and of a path.
    fn valid(&self) -> bool {
        let numbers: Vec<&str> = self.version.split('.').collect();
        self.schema_version == 1
            && numbers.len() == 3
            && numbers.iter().all(|number| {
                (1..=9).contains(&number.len()) && number.bytes().all(|byte| byte.is_ascii_digit())
            })
            && self.files.values().all(Listed::valid)
    }

    fn listed(&self, triple: &str, tool: HostTool) -> Result<&Listed, String> {
        self.files.get(tool.name()).ok_or_else(|| {
            format!(
                "host_tools_unavailable: {} is not listed for {triple}",
                tool.name()
            )
        })
    }
}

/// What the window shows on a Host's row. `error` is the failure's own text,
/// which starts with its code.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Download {
    host: String,
    port: u16,
    user: String,
    received: u64,
    total: Option<u64>,
    done: bool,
    error: Option<String>,
}

#[derive(Clone, Default)]
struct Transfer {
    received: u64,
    total: Option<u64>,
}

/// One platform's download: one at a time, whichever Hosts ask.
#[derive(Default)]
struct Turn {
    /// The last failure, so Hosts that waited for that download share its
    /// answer instead of each trying again.
    failed: Mutex<Option<(Instant, String)>>,
    /// How far it is, for the Hosts that wait.
    under_way: Mutex<Transfer>,
}

static TURNS: Mutex<BTreeMap<String, Arc<Turn>>> = Mutex::new(BTreeMap::new());

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

pub(crate) fn sha256_hex(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn unreachable(detail: impl std::fmt::Display) -> String {
    format!(
        "host_tools_unreachable: Dure couldn't download this Host's tools from GitHub: {detail}"
    )
}

fn wrong(detail: impl std::fmt::Display) -> String {
    format!("host_tools_wrong: The downloaded tools aren't the ones this app lists: {detail}")
}

/// The window reads the reason after the last words here.
fn not_kept(reason: impl std::fmt::Display) -> String {
    format!(
        "host_tools_not_kept: Dure couldn't keep the downloaded tools on this computer: {reason}"
    )
}

fn not_written(error: std::io::Error) -> String {
    if error.kind() == std::io::ErrorKind::StorageFull {
        return "host_tools_disk_full: Dure couldn't keep the downloaded tools: this computer's disk is full"
            .into();
    }
    not_kept(error)
}

/// The tools for one Host.
pub(crate) struct HostTools {
    resources: PathBuf,
    kept: PathBuf,
    releases: String,
    host: (String, u16, String),
    report: Box<dyn Fn(Download) + Send + Sync>,
}

impl HostTools {
    pub(crate) fn of<R: tauri::Runtime>(
        app: &tauri::AppHandle<R>,
        opts: &crate::ssh::SshOptions,
    ) -> Result<Self, String> {
        let unavailable = |error| format!("host_tools_unavailable: {error}");
        let resources = app.path().resource_dir().map_err(unavailable)?;
        let kept = app
            .path()
            .app_cache_dir()
            .map_err(unavailable)?
            .join("host-tools");
        let window = app.clone();
        let tools = Self::new(&resources, kept, opts, move |download| {
            if let Err(error) = window.emit(DOWNLOAD_EVENT, download) {
                eprintln!("[host tools] no window heard of a download: {error}");
            }
        });
        tools.forget_other_versions();
        Ok(tools)
    }

    pub(crate) fn new(
        resource_dir: &Path,
        kept: PathBuf,
        opts: &crate::ssh::SshOptions,
        report: impl Fn(Download) + Send + Sync + 'static,
    ) -> Self {
        Self {
            resources: resource_dir.join("resources"),
            kept,
            releases: RELEASES.into(),
            host: (
                opts.host.clone(),
                opts.port.unwrap_or(22),
                opts.user.clone(),
            ),
            report: Box::new(report),
        }
    }

    #[cfg(not(windows))]
    pub(crate) fn resources(&self) -> &Path {
        &self.resources
    }

    /// The program's SHA-256, known without a download.
    pub(crate) fn digest(&self, triple: &str, tool: HostTool) -> Result<String, String> {
        match self.staged(triple, tool)? {
            Some(bytes) => Ok(sha256_hex(&bytes)),
            None => Ok(self.list(triple)?.listed(triple, tool)?.sha256.clone()),
        }
    }

    /// The program itself, downloaded when it is listed and not kept yet.
    pub(crate) fn read(&self, triple: &str, tool: HostTool) -> Result<Vec<u8>, String> {
        if let Some(bytes) = self.staged(triple, tool)? {
            return Ok(bytes);
        }
        let list = self.list(triple)?;
        let listed = list.listed(triple, tool)?;
        let folder = self.folder(&list, triple);
        if let Some(bytes) = kept(&folder, tool.name(), listed) {
            return Ok(bytes);
        }
        self.download(triple, &list)?;
        kept(&folder, tool.name(), listed).ok_or_else(|| not_kept("the files changed"))
    }

    fn staged(&self, triple: &str, tool: HostTool) -> Result<Option<Vec<u8>>, String> {
        let path = tool.staged(&self.resources, triple);
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            return Ok(None);
        };
        if !metadata.is_file() || metadata.len() == 0 || metadata.len() > MAX_PROGRAM_BYTES {
            return Err(format!(
                "host_tools_unavailable: the staged {} is not a bounded regular file",
                tool.name()
            ));
        }
        std::fs::read(&path)
            .map(Some)
            .map_err(|error| format!("host_tools_unavailable: {}: {error}", tool.name()))
    }

    fn list(&self, triple: &str) -> Result<List, String> {
        let path = self
            .resources
            .join("hmux-remote")
            .join(triple)
            .join("download.json");
        let missing = || {
            format!("host_tools_unavailable: this Dure build does not carry the tools for {triple}")
        };
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .map_err(|_| missing())?
            .take(MAX_LIST_BYTES)
            .read_to_end(&mut bytes)
            .map_err(|_| missing())?;
        let list: List = serde_json::from_slice(&bytes)
            .map_err(|error| format!("host_tools_unavailable: the list for {triple}: {error}"))?;
        if !list.valid() {
            return Err(format!(
                "host_tools_unavailable: the list for {triple} is invalid"
            ));
        }
        Ok(list)
    }

    fn folder(&self, list: &List, triple: &str) -> PathBuf {
        self.kept.join(&list.version).join(triple)
    }

    fn forget_other_versions(&self) {
        let versions: Vec<String> = std::fs::read_dir(self.resources.join("hmux-remote"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| self.list(entry.file_name().to_str()?).ok())
            .map(|list| list.version)
            .collect();
        if versions.is_empty() {
            return;
        }
        for entry in std::fs::read_dir(&self.kept)
            .into_iter()
            .flatten()
            .flatten()
        {
            if !versions
                .iter()
                .any(|version| entry.file_name() == **version)
            {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
    }

    fn say(&self, transfer: &Transfer, done: bool, error: Option<String>) {
        let (host, port, user) = self.host.clone();
        (self.report)(Download {
            host,
            port,
            user,
            received: transfer.received,
            total: transfer.total,
            done,
            error,
        });
    }

    /// The Host has what it needs, so its row has nothing left to say. Another
    /// Host's download, or another computer, may have brought it.
    pub(crate) fn provided(&self) {
        self.say(&Transfer::default(), true, None);
    }

    fn download(&self, triple: &str, list: &List) -> Result<(), String> {
        let asked = Instant::now();
        let turn = Arc::clone(lock(&TURNS).entry(triple.into()).or_default());
        let mut failed = loop {
            match turn.failed.try_lock() {
                Ok(failed) => break failed,
                Err(TryLockError::Poisoned(failed)) => break failed.into_inner(),
                Err(TryLockError::WouldBlock) => {
                    let shared = lock(&turn.under_way).clone();
                    self.say(&shared, false, None);
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        };
        let folder = self.folder(list, triple);
        let result = if list
            .files
            .iter()
            .all(|(name, listed)| kept(&folder, name, listed).is_some())
        {
            Ok(())
        } else if let Some((_, error)) = failed.as_ref().filter(|(at, _)| *at > asked) {
            Err(error.clone())
        } else {
            let result = self.fetch(triple, list, &turn.under_way);
            *failed = result
                .as_ref()
                .err()
                .map(|error| (Instant::now(), error.clone()));
            *lock(&turn.under_way) = Transfer::default();
            result
        };
        self.say(
            &Transfer::default(),
            result.is_ok(),
            result.as_ref().err().cloned(),
        );
        result
    }

    fn fetch(&self, triple: &str, list: &List, under_way: &Mutex<Transfer>) -> Result<(), String> {
        let url = format!(
            "{}/v{version}/Dure_host-tools_{version}_{triple}.tar.gz",
            self.releases,
            version = list.version
        );
        let room = list.files.values().map(|file| file.size).sum::<u64>() + ARCHIVE_OVERHEAD;
        let limits = Limits {
            bytes: room,
            within: DOWNLOAD_WITHIN,
        };
        let progress = |received, total| {
            let transfer = Transfer { received, total };
            *lock(under_way) = transfer.clone();
            self.say(&transfer, false, None);
        };
        let mut archive = Vec::new();
        // Every caller is on a thread for blocking work, as the SSH calls
        // around it need; on an async one this would panic.
        tauri::async_runtime::block_on(download(&url, &limits, progress, &mut archive)).map_err(
            |failure| match failure {
                Failure::Unreachable(detail) => unreachable(detail),
                Failure::TooLarge => wrong("the archive is too large"),
                Failure::NotWritten(error) => not_written(error),
            },
        )?;
        let programs = unpack(&archive, &list.files, room)?;
        let folder = self.folder(list, triple);
        std::fs::create_dir_all(&folder).map_err(not_written)?;
        for (name, bytes) in programs {
            let mut file = tempfile::NamedTempFile::new_in(&folder).map_err(not_written)?;
            file.write_all(&bytes).map_err(not_written)?;
            file.persist(folder.join(name))
                .map_err(|failed| not_written(failed.error))?;
        }
        Ok(())
    }
}

fn kept(folder: &Path, name: &str, listed: &Listed) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    std::fs::File::open(folder.join(name))
        .ok()?
        .take(listed.size + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    listed.is(&bytes).then_some(bytes)
}

/// Exactly the listed programs out of the archive, each one checked.
fn unpack(
    archive: &[u8],
    list: &BTreeMap<String, Listed>,
    room: u64,
) -> Result<Vec<(String, Vec<u8>)>, String> {
    let mut found = BTreeMap::new();
    let mut tar = tar::Archive::new(flate2::read::GzDecoder::new(archive).take(room));
    for entry in tar.entries().map_err(wrong)? {
        let mut entry = entry.map_err(wrong)?;
        if entry.header().entry_type().is_dir() {
            continue;
        }
        let path = entry.path().map_err(wrong)?.to_string_lossy().into_owned();
        let name = path
            .strip_prefix("host-tools/")
            .unwrap_or(&path)
            .to_string();
        let listed = list
            .get(&name)
            .filter(|listed| entry.header().entry_type().is_file() && entry.size() == listed.size)
            .ok_or_else(|| wrong(&name))?;
        let mut bytes = Vec::new();
        entry.read_to_end(&mut bytes).map_err(wrong)?;
        if !listed.is(&bytes) {
            return Err(wrong(&name));
        }
        found.insert(name, bytes);
    }
    if found.len() != list.len() {
        return Err(wrong("a program is missing"));
    }
    Ok(found.into_iter().collect())
}

#[cfg(test)]
pub(crate) mod tests;
