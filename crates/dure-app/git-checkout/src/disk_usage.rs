//! What a checkout occupies on disk.

#[cfg(unix)]
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Generated build output is a directory with this name: Cargo's and Maven's
/// `target`. The rule matches the repository's disk reclaimer
/// (`scripts/lib/disk-reclaim.mjs`); `test-vectors/build-output-v1.json` holds
/// cases both implementations must answer alike.
const BUILD_OUTPUT_DIRECTORY: &str = "target";
/// Deep enough for `crates/<name>/target` and `mobile/src-tauri/target`, and
/// bounded so a deep source tree is never walked in full.
const MAX_BUILD_OUTPUT_DEPTH: i32 = 5;
/// Never build output of this checkout: Git's store, package installs, other
/// checkouts nested under it, and the reclaimer's own quarantine.
const SKIPPED_DIRECTORIES: [&str; 6] = [
    ".git",
    "node_modules",
    "dist",
    ".worktrees",
    ".claude-worktrees",
    ".dure-reclaim",
];

/// The build output directories of one checkout. A nested `target` inside one
/// is part of it and is not listed again; symbolic links are not followed.
pub(super) fn build_output_directories(checkout: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    collect_build_outputs(checkout, MAX_BUILD_OUTPUT_DEPTH, &mut found);
    found.sort();
    found
}

fn collect_build_outputs(directory: &Path, remaining: i32, found: &mut Vec<PathBuf>) {
    if remaining < 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            continue;
        }
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if SKIPPED_DIRECTORIES.contains(&name) {
            continue;
        }
        if name == BUILD_OUTPUT_DIRECTORY {
            found.push(entry.path());
        } else {
            collect_build_outputs(&entry.path(), remaining - 1, found);
        }
    }
}

/// Bytes the checkout's build output occupies.
pub(super) fn build_output_bytes(checkout: &Path) -> u64 {
    build_output_directories(checkout)
        .iter()
        .map(|directory| disk_usage(directory))
        .sum()
}

/// Bytes removing `root` frees, ignored build output included. Symbolic links
/// are counted, never followed. A file with several hard links counts once,
/// and only when every link lies under `root` (Cargo links each built binary
/// into `deps/`); one also linked from outside, such as a package store's
/// shared copy, stays on disk and is left out. An entry that cannot be read
/// counts as nothing: the total never overstates what removal frees.
pub(super) fn disk_usage(root: &Path) -> u64 {
    let mut tally = AllocatedBytes::default();
    let mut pending = vec![root.to_path_buf()];
    while let Some(directory) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            tally.add(&metadata);
            if metadata.is_dir() {
                pending.push(entry.path());
            }
        }
    }
    tally.total()
}

#[derive(Default)]
struct AllocatedBytes {
    single: u64,
    /// Files with more than one hard link, by device and inode.
    #[cfg(unix)]
    shared: HashMap<(u64, u64), SharedFile>,
}

/// Counted once all of its links are seen.
#[cfg(unix)]
struct SharedFile {
    links: u64,
    seen: u64,
    bytes: u64,
}

impl AllocatedBytes {
    #[cfg(unix)]
    fn add(&mut self, metadata: &std::fs::Metadata) {
        use std::os::unix::fs::MetadataExt;
        let bytes = metadata.blocks() * 512;
        if !metadata.is_file() || metadata.nlink() <= 1 {
            self.single += bytes;
            return;
        }
        self.shared
            .entry((metadata.dev(), metadata.ino()))
            .or_insert(SharedFile {
                links: metadata.nlink(),
                seen: 0,
                bytes,
            })
            .seen += 1;
    }

    #[cfg(not(unix))]
    fn add(&mut self, metadata: &std::fs::Metadata) {
        self.single += metadata.len();
    }

    #[cfg(unix)]
    fn total(self) -> u64 {
        self.single
            + self
                .shared
                .into_values()
                .filter(|file| file.seen == file.links)
                .map(|file| file.bytes)
                .sum::<u64>()
    }

    #[cfg(not(unix))]
    fn total(self) -> u64 {
        self.single
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde::Deserialize;
    use std::fs;

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Vectors {
        schema_version: u16,
        cases: Vec<Case>,
    }

    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase", deny_unknown_fields)]
    struct Case {
        name: String,
        directories: Vec<String>,
        #[serde(default)]
        symlinks: Vec<[String; 2]>,
        build_outputs: Vec<String>,
    }

    #[test]
    fn build_output_discovery_matches_the_shared_vectors() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../test-vectors/build-output-v1.json")).unwrap();
        assert_eq!(vectors.schema_version, 1);
        for case in vectors.cases {
            let temporary = tempfile::tempdir().unwrap();
            let root = temporary.path().canonicalize().unwrap();
            for directory in &case.directories {
                fs::create_dir_all(root.join(directory)).unwrap();
            }
            for [link, target] in &case.symlinks {
                std::os::unix::fs::symlink(root.join(target), root.join(link)).unwrap();
            }
            let found: Vec<String> = build_output_directories(&root)
                .into_iter()
                .map(|path| {
                    path.strip_prefix(&root)
                        .unwrap()
                        .to_string_lossy()
                        .into_owned()
                })
                .collect();
            let mut expected = case.build_outputs.clone();
            expected.sort();
            assert_eq!(found, expected, "{}", case.name);
        }
    }

    #[test]
    fn a_hard_linked_file_counts_once_and_only_when_every_link_is_inside() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("target");
        fs::create_dir_all(root.join("deps")).unwrap();
        fs::write(root.join("deps/tool"), vec![7_u8; 64 * 1024]).unwrap();
        fs::hard_link(root.join("deps/tool"), root.join("tool")).unwrap();
        let one_copy = disk_usage(&root.join("deps"));
        assert_eq!(
            one_copy, 0,
            "a link outside the measured tree keeps the file"
        );
        let both = disk_usage(&root);
        let deps_directory = fs::metadata(root.join("deps")).unwrap();
        use std::os::unix::fs::MetadataExt;
        let file = fs::metadata(root.join("tool")).unwrap();
        assert_eq!(both, deps_directory.blocks() * 512 + file.blocks() * 512);
    }

    #[test]
    fn build_output_bytes_sum_every_output_directory() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::create_dir_all(root.join("crates/a/target")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("target/debug/out"), vec![1_u8; 32 * 1024]).unwrap();
        fs::write(root.join("crates/a/target/out"), vec![1_u8; 32 * 1024]).unwrap();
        fs::write(root.join("src/lib.rs"), vec![1_u8; 512 * 1024]).unwrap();
        assert_eq!(
            build_output_bytes(root),
            disk_usage(&root.join("target")) + disk_usage(&root.join("crates/a/target"))
        );
        assert!(
            build_output_bytes(root) < 512 * 1024,
            "sources are not build output"
        );
    }
}
