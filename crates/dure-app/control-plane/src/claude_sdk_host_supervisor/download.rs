//! How far a host's download of Claude's chat runtime is, for showing only.
//!
//! The host downloads it before its first Query runs, into a folder named for
//! its own process (`provider-drivers/claude/claude-runtime-provision.mjs`).
//! That folder is the only record: what it holds is what has arrived, and it
//! is gone afterwards.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use super::{SDK_MANIFEST_MAX_BYTES, read_json};

/// Beside the SDK's `package.json`: the runtime of each platform, with its size.
const SDK_RUNTIMES: &str = "node_modules/@anthropic-ai/claude-agent-sdk/manifest.json";
/// What a download writes into its folder.
const ARRIVING: &str = "claude-source";
/// The driver accepts no larger runtime, so a larger number is none of one.
const MAX_BYTES: u64 = 512 * 1024 * 1024;

/// How much process `process_id` has downloaded so far, or `None` when it
/// downloads nothing. A download that starts over counts from 0 again.
pub(super) fn arrived_bytes(runtime_root: &Path, process_id: u32) -> Option<u64> {
    let prefix = format!(".provision-{process_id}-");
    fs::read_dir(runtime_root)
        .ok()?
        .filter_map(Result::ok)
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix))
        })
        .filter(|entry| {
            // Never through a link, and nothing another account put there.
            fs::symlink_metadata(entry.path())
                .is_ok_and(|found| found.is_dir() && found.uid() == unsafe { libc::geteuid() })
        })
        .map(|entry| {
            fs::symlink_metadata(entry.path().join(ARRIVING))
                .ok()
                .filter(fs::Metadata::is_file)
                .map_or(0, |file| file.len().min(MAX_BYTES))
        })
        .max()
}

/// The size of the runtime that the SDK beside `entrypoint` pins for this
/// computer, or `None` when its manifest doesn't say.
pub(super) fn pinned_bytes(entrypoint: &Path) -> Option<u64> {
    let runtimes = read_json(
        &entrypoint.parent()?.join(SDK_RUNTIMES),
        SDK_MANIFEST_MAX_BYTES,
    )?;
    let system = if cfg!(target_os = "macos") {
        "darwin"
    } else {
        "linux"
    };
    let architecture = if cfg!(target_arch = "aarch64") {
        "arm64"
    } else {
        "x64"
    };
    // The Node.js that Dure brings is built for glibc, so never `-musl`.
    runtimes["platforms"][format!("{system}-{architecture}")]["size"]
        .as_u64()
        .filter(|size| (1..=MAX_BYTES).contains(size))
}
