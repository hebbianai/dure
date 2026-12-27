//! The programs Dure runs on an SSH Host, one set for each platform (#4117).
//!
//! A build from source carries the ones it staged. A release carries only
//! their list: `download.json` beside each platform's `install.json`, with the size
//! and SHA-256 of every program, written when the app was packaged. The
//! programs are then downloaded from the release of this app's own version,
//! when a Host first needs them, and kept in the app's cache. A listed program
//! leaves here only as bytes that have the listed size and digest.

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError, TryLockError};
use std::time::{Duration, Instant};
use tauri::{Emitter, Manager};

const VERSION: &str = env!("CARGO_PKG_VERSION");
const RELEASES: &str = "https://github.com/hebbianai/dure/releases/download";
const DOWNLOAD_EVENT: &str = "dure://ssh/host-tools";
const MAX_LIST_BYTES: u64 = 16 * 1024;
const MAX_PROGRAM_BYTES: u64 = 256 * 1024 * 1024;
/// What an archive may have beyond its programs: tar's headers and padding.
const ARCHIVE_OVERHEAD: u64 = 64 * 1024;
const REPORT_EVERY: usize = 512 * 1024;
const CONNECT_WITHIN: Duration = Duration::from_secs(15);
const SILENT_FOR: Duration = Duration::from_secs(30);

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
            Self::CheckoutHelper => "dure-git-checkout-helper",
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
    fn is(&self, bytes: &[u8]) -> bool {
        bytes.len() as u64 == self.size && sha256_hex(bytes) == self.sha256
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct List {
    schema_version: u8,
    files: BTreeMap<String, Listed>,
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
    triple: String,
    received: u64,
    total: Option<u64>,
}

/// The transfer under way, for the other Hosts that wait for it.
static UNDER_WAY: Mutex<Option<Transfer>> = Mutex::new(None);
/// One download at a time; it holds the last failure, so Hosts that waited for
/// that download share its answer instead of each trying again.
static TURN: Mutex<Option<(Instant, String, String)>> = Mutex::new(None);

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

fn not_kept(detail: impl std::fmt::Display) -> String {
    format!(
        "host_tools_not_kept: Dure couldn't keep the downloaded tools on this computer: {detail}"
    )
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
            None => Ok(self.listed(triple, tool)?.sha256),
        }
    }

    /// The program itself, downloaded when it is listed and not kept yet.
    pub(crate) fn read(&self, triple: &str, tool: HostTool) -> Result<Vec<u8>, String> {
        if let Some(bytes) = self.staged(triple, tool)? {
            return Ok(bytes);
        }
        let listed = self.listed(triple, tool)?;
        if let Some(bytes) = self.kept(triple, tool.name(), &listed) {
            return Ok(bytes);
        }
        self.download(triple)?;
        self.kept(triple, tool.name(), &listed)
            .ok_or_else(|| not_kept("the files changed"))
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

    fn list(&self, triple: &str) -> Result<BTreeMap<String, Listed>, String> {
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
        if list.schema_version != 1
            || list
                .files
                .values()
                .any(|file| file.size == 0 || file.size > MAX_PROGRAM_BYTES)
        {
            return Err(format!(
                "host_tools_unavailable: the list for {triple} is invalid"
            ));
        }
        Ok(list.files)
    }

    fn listed(&self, triple: &str, tool: HostTool) -> Result<Listed, String> {
        self.list(triple)?.remove(tool.name()).ok_or_else(|| {
            format!(
                "host_tools_unavailable: {} is not listed for {triple}",
                tool.name()
            )
        })
    }

    fn folder(&self, triple: &str) -> PathBuf {
        self.kept.join(VERSION).join(triple)
    }

    fn kept(&self, triple: &str, name: &str, listed: &Listed) -> Option<Vec<u8>> {
        let mut bytes = Vec::new();
        std::fs::File::open(self.folder(triple).join(name))
            .ok()?
            .take(listed.size + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        listed.is(&bytes).then_some(bytes)
    }

    fn forget_other_versions(&self) {
        for entry in std::fs::read_dir(&self.kept)
            .into_iter()
            .flatten()
            .flatten()
        {
            if entry.file_name() != VERSION {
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

    fn download(&self, triple: &str) -> Result<(), String> {
        let asked = Instant::now();
        let mut turn = loop {
            match TURN.try_lock() {
                Ok(turn) => break turn,
                Err(TryLockError::Poisoned(turn)) => break turn.into_inner(),
                Err(TryLockError::WouldBlock) => {
                    let shared = under_way()
                        .clone()
                        .filter(|transfer| transfer.triple == triple);
                    self.say(&shared.unwrap_or_default(), false, None);
                    std::thread::sleep(Duration::from_millis(250));
                }
            }
        };
        let list = self.list(triple)?;
        let result = if list
            .iter()
            .all(|(name, listed)| self.kept(triple, name, listed).is_some())
        {
            Ok(())
        } else if let Some((_, _, error)) = turn
            .as_ref()
            .filter(|(at, failed, _)| *at > asked && failed == triple)
        {
            Err(error.clone())
        } else {
            let result = self.fetch(triple, &list);
            *turn = result
                .as_ref()
                .err()
                .map(|error| (Instant::now(), triple.to_string(), error.clone()));
            *under_way() = None;
            result
        };
        self.say(
            &Transfer::default(),
            result.is_ok(),
            result.as_ref().err().cloned(),
        );
        result
    }

    fn fetch(&self, triple: &str, list: &BTreeMap<String, Listed>) -> Result<(), String> {
        let url = format!(
            "{}/v{VERSION}/Dure_host-tools_{VERSION}_{triple}.tar.gz",
            self.releases
        );
        let room = list.values().map(|file| file.size).sum::<u64>() + ARCHIVE_OVERHEAD;
        let archive = tauri::async_runtime::block_on(self.transfer(triple, &url, room))?;
        let programs = unpack(&archive, list, room)?;
        let folder = self.folder(triple);
        std::fs::create_dir_all(&folder).map_err(not_kept)?;
        for (name, bytes) in programs {
            let mut file = tempfile::NamedTempFile::new_in(&folder).map_err(not_kept)?;
            file.write_all(&bytes).map_err(not_kept)?;
            file.persist(folder.join(name)).map_err(not_kept)?;
        }
        Ok(())
    }

    async fn transfer(&self, triple: &str, url: &str, room: u64) -> Result<Vec<u8>, String> {
        // The release redirects to a signed address, which no message repeats.
        let failed = |error: reqwest::Error| unreachable(error.without_url());
        // reqwest is built with `rustls-no-provider`; a second install is a
        // harmless Err.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let client = reqwest::Client::builder()
            .https_only(self.releases == RELEASES)
            .connect_timeout(CONNECT_WITHIN)
            .read_timeout(SILENT_FOR)
            .user_agent(concat!("dure/", env!("CARGO_PKG_VERSION")))
            .build()
            .map_err(failed)?;
        let mut transfer = Transfer {
            triple: triple.into(),
            ..Transfer::default()
        };
        self.say(&transfer, false, None);
        let mut response = client
            .get(url)
            .send()
            .await
            .and_then(reqwest::Response::error_for_status)
            .map_err(failed)?;
        transfer.total = response.content_length();
        let mut archive = Vec::new();
        let mut reported = 0;
        while let Some(chunk) = response.chunk().await.map_err(failed)? {
            if (archive.len() + chunk.len()) as u64 > room {
                return Err(wrong("the archive is too large"));
            }
            archive.extend_from_slice(&chunk);
            if archive.len() - reported >= REPORT_EVERY {
                reported = archive.len();
                transfer.received = reported as u64;
                *under_way() = Some(transfer.clone());
                self.say(&transfer, false, None);
            }
        }
        Ok(archive)
    }
}

fn under_way() -> std::sync::MutexGuard<'static, Option<Transfer>> {
    UNDER_WAY.lock().unwrap_or_else(PoisonError::into_inner)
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
mod tests;
