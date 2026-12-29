//! What a checkout occupies on disk, measured in one walk.
//!
//! A walk can be stopped between folders, and callers run it at background
//! priority (`background.rs`), so measuring never competes with builds.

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

/// Git's own entry: a repository or a worktree starts where one lies.
const GIT_ENTRY: &str = ".git";

/// What a walk reads.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Measure {
    /// Only the folders that may hold build output, and that output.
    BuildOutput,
    /// The whole checkout, with its build output counted in the same walk.
    Everything,
}

#[derive(Debug, Default, Eq, PartialEq)]
pub(super) struct Usage {
    /// Bytes removing the whole checkout frees; 0 unless everything was read.
    pub(super) total_bytes: u64,
    pub(super) build_output_bytes: u64,
    /// The build output folders, sorted.
    pub(super) build_outputs: Vec<PathBuf>,
    /// An incomplete scan cannot authorize deletion.
    pub(super) incomplete: bool,
    /// Only folders without a nested repository, sorted by path.
    pub(super) build_output_sizes: Vec<(PathBuf, u64)>,
    /// A `.git` entry lies below the root, other than the root's own: another
    /// repository or worktree, which removing the root would delete with it.
    /// Read only when everything is.
    pub(super) holds_repository: bool,
}

/// A walk stopped before its end. It is no [`Usage`], so nothing takes a part
/// for the whole.
#[derive(Debug, Eq, PartialEq)]
pub(super) struct StoppedWalk {
    /// Build output read until then: there is at least this much.
    pub(super) build_output_bytes: u64,
}

/// Where a folder stands under the build output rule.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Place {
    /// Searched for build output: folders this many levels further down are
    /// still searched.
    Searching(i32),
    /// Inside build output index `usize`. A `target` within it is part of it.
    BuildOutput(usize),
    /// Neither: skipped by name, or below the searched depth.
    Elsewhere,
}

impl Place {
    fn of_child(self, name: Option<&str>, next_output_index: usize) -> Self {
        let Self::Searching(remaining) = self else {
            return self;
        };
        match name {
            Some(name) if SKIPPED_DIRECTORIES.contains(&name) => Self::Elsewhere,
            Some(BUILD_OUTPUT_DIRECTORY) => Self::BuildOutput(next_output_index),
            Some(_) if remaining > 0 => Self::Searching(remaining - 1),
            _ => Self::Elsewhere,
        }
    }
}

/// Apply the same depth, exclusions and directory name to a reclaim request
/// as to the scan that offered it. Only the outermost target is ever offered.
pub(super) fn is_build_output_path(path: &Path) -> bool {
    let mut place = Place::Searching(MAX_BUILD_OUTPUT_DEPTH);
    for part in path {
        if !matches!(place, Place::Searching(_)) {
            return false;
        }
        place = place.of_child(part.to_str(), 0);
    }
    matches!(place, Place::BuildOutput(_))
}

/// Measures `root`, or as much of it as was read once `stopped` says so, asked
/// before each folder and periodically inside large folders.
/// Symbolic links are counted, never followed. A file with several hard links counts once, and
/// only when every link lies in the measured part (Cargo links each built
/// binary into `deps/`); one also linked from outside, such as a package
/// store's shared copy, stays on disk and is left out. An entry that cannot
/// be read counts as nothing, so a total never overstates what removal frees.
pub(super) fn measure(
    root: &Path,
    what: Measure,
    stopped: impl Fn() -> bool,
) -> Result<Usage, StoppedWalk> {
    let mut total = AllocatedBytes::default();
    let mut build_output = AllocatedBytes::default();
    let mut build_outputs = Vec::new();
    let mut per_output: Vec<(AllocatedBytes, bool)> = Vec::new();
    let mut incomplete = false;
    let mut holds_repository = false;
    let mut pending = vec![(root.to_path_buf(), Place::Searching(MAX_BUILD_OUTPUT_DEPTH))];
    while let Some((directory, place)) = pending.pop() {
        if stopped() {
            return Err(StoppedWalk {
                build_output_bytes: build_output.total(),
            });
        }
        let Ok(entries) = std::fs::read_dir(&directory) else {
            incomplete = true;
            continue;
        };
        for (index, entry) in entries.enumerate() {
            if index != 0 && index % 256 == 0 && stopped() {
                return Err(StoppedWalk {
                    build_output_bytes: build_output.total(),
                });
            }
            let Ok(entry) = entry else {
                incomplete = true;
                continue;
            };
            // While only searching for `target` folders, avoid calling
            // `lstat` (`entry.metadata()`) on every regular file in the source
            // tree: `file_type()` reads `d_type` directly from `readdir`
            // without following symlinks.
            if what == Measure::BuildOutput
                && let Place::Searching(remaining) = place
            {
                let file_name = entry.file_name();
                let name = file_name.to_str();
                if name.is_some_and(|name| SKIPPED_DIRECTORIES.contains(&name)) {
                    continue;
                }
                let is_target = name == Some(BUILD_OUTPUT_DIRECTORY);
                if !is_target && (remaining == 0 || name.is_none()) {
                    continue;
                }
                let Ok(file_type) = entry.file_type() else {
                    incomplete = true;
                    continue;
                };
                if !file_type.is_dir() {
                    continue;
                }
                if is_target {
                    let Ok(metadata) = entry.metadata() else {
                        incomplete = true;
                        continue;
                    };
                    let output_index = build_outputs.len();
                    build_output.add(&metadata);
                    build_outputs.push(entry.path());
                    let mut target_bytes = AllocatedBytes::default();
                    target_bytes.add(&metadata);
                    per_output.push((target_bytes, false));
                    pending.push((entry.path(), Place::BuildOutput(output_index)));
                } else {
                    pending.push((entry.path(), Place::Searching(remaining - 1)));
                }
                continue;
            }
            let Ok(metadata) = entry.metadata() else {
                incomplete = true;
                continue;
            };
            holds_repository |= what == Measure::Everything
                && directory.as_path() != root
                && entry.file_name() == GIT_ENTRY;
            let entry_place = if metadata.is_dir() {
                place.of_child(entry.file_name().to_str(), build_outputs.len())
            } else {
                place
            };
            if what == Measure::Everything {
                total.add(&metadata);
            }
            if let Place::BuildOutput(output_index) = entry_place {
                build_output.add(&metadata);
                if output_index == per_output.len() {
                    build_outputs.push(entry.path());
                    per_output.push((AllocatedBytes::default(), false));
                }
                let (bytes, nested) = &mut per_output[output_index];
                bytes.add(&metadata);
                *nested |= entry.file_name() == GIT_ENTRY;
            }
            if !metadata.is_dir() {
                continue;
            }
            if what == Measure::Everything || entry_place != Place::Elsewhere {
                pending.push((entry.path(), entry_place));
            }
        }
    }
    let mut build_output_sizes: Vec<_> = build_outputs
        .iter()
        .zip(per_output)
        .filter(|(_, (_, nested))| !nested)
        .map(|(path, (bytes, _))| (path.clone(), bytes.total()))
        .collect();
    build_output_sizes.sort_by(|left, right| left.0.cmp(&right.0));
    build_outputs.sort();
    Ok(Usage {
        incomplete,
        total_bytes: total.total(),
        build_output_bytes: build_output.total(),
        build_outputs,
        build_output_sizes,
        holds_repository,
    })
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
    use std::cell::Cell;
    use std::fs;
    use std::os::unix::fs::MetadataExt;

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

    /// Bytes removing `root` frees, ignored build output included.
    fn disk_usage(root: &Path) -> u64 {
        measure(root, Measure::Everything, || false)
            .unwrap()
            .total_bytes
    }

    fn found(root: &Path, what: Measure) -> Vec<String> {
        measure(root, what, || false)
            .unwrap()
            .build_outputs
            .into_iter()
            .map(|path| {
                path.strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .into_owned()
            })
            .collect()
    }

    #[test]
    fn build_output_discovery_matches_the_shared_vectors() {
        let vectors: Vectors =
            serde_json::from_str(include_str!("../test-vectors/build-output-v1.json")).unwrap();
        assert_eq!(vectors.schema_version, 1);
        for case in vectors.cases {
            let temporary = tempfile::tempdir().unwrap();
            let root = dunce::canonicalize(temporary.path()).unwrap();
            for directory in &case.directories {
                fs::create_dir_all(root.join(directory)).unwrap();
            }
            for [link, target] in &case.symlinks {
                std::os::unix::fs::symlink(root.join(target), root.join(link)).unwrap();
            }
            let mut expected = case.build_outputs.clone();
            expected.sort();
            assert_eq!(
                found(&root, Measure::BuildOutput),
                expected,
                "{}",
                case.name
            );
            assert_eq!(found(&root, Measure::Everything), expected, "{}", case.name);
        }
    }

    #[test]
    fn a_hard_linked_file_counts_once_and_only_when_every_link_is_inside() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().join("target");
        fs::create_dir_all(root.join("deps")).unwrap();
        fs::write(root.join("deps/tool"), vec![7_u8; 64 * 1024]).unwrap();
        fs::hard_link(root.join("deps/tool"), root.join("tool")).unwrap();
        assert_eq!(
            disk_usage(&root.join("deps")),
            0,
            "a link outside the measured tree keeps the file"
        );
        let deps_directory = fs::metadata(root.join("deps")).unwrap();
        let file = fs::metadata(root.join("tool")).unwrap();
        assert_eq!(
            disk_usage(&root),
            deps_directory.blocks() * 512 + file.blocks() * 512
        );
    }

    #[test]
    fn one_walk_counts_the_checkout_and_its_build_output() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::create_dir_all(root.join("crates/a/target")).unwrap();
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(root.join("target/debug/out"), vec![1_u8; 32 * 1024]).unwrap();
        fs::write(root.join("crates/a/target/out"), vec![1_u8; 32 * 1024]).unwrap();
        fs::write(root.join("src/lib.rs"), vec![1_u8; 512 * 1024]).unwrap();
        let everything = measure(root, Measure::Everything, || false).unwrap();
        let build_only = measure(root, Measure::BuildOutput, || false).unwrap();
        assert_eq!(everything.total_bytes, disk_usage(root));
        assert_eq!(build_only.total_bytes, 0, "nothing else was read");
        assert_eq!(everything.build_output_bytes, build_only.build_output_bytes);
        assert_eq!(
            build_only.build_output_bytes,
            disk_usage(&root.join("target"))
                + fs::metadata(root.join("target")).unwrap().blocks() * 512
                + disk_usage(&root.join("crates/a/target"))
                + fs::metadata(root.join("crates/a/target")).unwrap().blocks() * 512,
            "each build output folder with its own entry"
        );
        assert!(
            build_only.build_output_bytes < 512 * 1024,
            "sources are not build output"
        );
        assert!(everything.total_bytes > 512 * 1024);
    }

    #[test]
    fn a_repository_below_the_root_is_reported_but_not_the_roots_own() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        fs::write(root.join(".git"), "gitdir: elsewhere\n").unwrap();
        let read = || measure(root, Measure::Everything, || false).unwrap();
        assert!(!read().holds_repository);
        fs::create_dir_all(root.join(".worktrees/clone/.git")).unwrap();
        assert!(read().holds_repository, "an ignored clone");
        assert!(
            !measure(root, Measure::BuildOutput, || false)
                .unwrap()
                .holds_repository,
            "only a whole walk looks"
        );
    }

    #[test]
    fn a_stopped_walk_says_how_much_build_output_it_had_read() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path();
        fs::create_dir_all(root.join("target/debug")).unwrap();
        fs::write(root.join("target/first"), vec![1_u8; 32 * 1024]).unwrap();
        fs::write(root.join("target/debug/second"), vec![1_u8; 64 * 1024]).unwrap();
        let stopped_after = |folders: usize| {
            let read = Cell::new(0);
            measure(root, Measure::Everything, || {
                read.replace(read.get() + 1) == folders
            })
        };
        assert_eq!(
            stopped_after(0),
            Err(StoppedWalk {
                build_output_bytes: 0
            })
        );
        // The root and `target` were read, `target/debug` was not.
        let part = stopped_after(2).unwrap_err().build_output_bytes;
        let whole = stopped_after(3).unwrap().build_output_bytes;
        assert!(
            part >= 32 * 1024 && part + 64 * 1024 <= whole,
            "{part} of {whole}"
        );
    }
}
