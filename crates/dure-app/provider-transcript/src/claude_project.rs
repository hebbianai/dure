//! The folder Claude keeps one project's conversations in, and the one a
//! conversation goes on in.

use crate::{MAX_SESSION_BYTES, bounded_prefix, claude_conversation_copies, safe_id};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The longest key Claude uses as it is.
const MAX_PLAIN_KEY_LENGTH: usize = 200;

/// The name of the folder under `projects` that holds the conversations
/// started in `path`, as Claude itself derives it (Claude Agent SDK 0.3.234,
/// Claude Code 2.1.337): every UTF-16 unit that is not an ASCII letter or digit
/// becomes `-`, and a key above 200 units is cut there and gains the base-36
/// absolute value of the path's signed 32-bit hash.
#[must_use]
pub fn claude_project_key(path: &str) -> String {
    let mut hash = 0_i32;
    let mut key = String::new();
    for unit in path.encode_utf16() {
        hash = hash.wrapping_mul(31).wrapping_add(i32::from(unit));
        key.push(
            u8::try_from(unit)
                .ok()
                .filter(u8::is_ascii_alphanumeric)
                .map_or('-', char::from),
        );
    }
    if key.len() > MAX_PLAIN_KEY_LENGTH {
        key.truncate(MAX_PLAIN_KEY_LENGTH);
        key.push('-');
        key.push_str(&base_36(hash.unsigned_abs()));
    }
    key
}

fn base_36(mut value: u32) -> String {
    let mut digits = Vec::new();
    loop {
        digits.extend(char::from_digit(value % 36, 36));
        value /= 36;
        if value == 0 {
            break;
        }
    }
    digits.iter().rev().collect()
}

/// Why no folder inside the asked one continues a conversation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ClaudeFolderRefusal {
    /// Claude has no record of the conversation.
    NotRecorded,
    /// Its record doesn't say which folder it started in.
    Unknown,
    /// The folder it started in is gone.
    Missing(PathBuf),
    /// The folder it started in is elsewhere.
    Outside(PathBuf),
    /// The folder it started in now leads to another one, where Claude
    /// doesn't look for this conversation.
    Moved(PathBuf),
}

/// The folder Claude finds `conversation_id` in, when that is `base`, an
/// absolute folder, or one inside it once links are resolved. Claude keeps a
/// conversation under the folder it started in and resumes it only there.
/// `base` itself wins; otherwise the most recently written copy that names a
/// usable folder does.
pub fn claude_conversation_folder(
    projects: &Path,
    conversation_id: &str,
    base: &Path,
) -> Result<PathBuf, ClaudeFolderRefusal> {
    if !safe_id(conversation_id) {
        return Err(ClaudeFolderRefusal::NotRecorded);
    }
    let mut copies: Vec<_> = claude_conversation_copies(projects, conversation_id).collect();
    let root = base.canonicalize().unwrap_or_else(|_| base.to_path_buf());
    // Claude never sees the prefix Windows puts before a resolved folder.
    let root_name = root.to_string_lossy();
    let root_key = claude_project_key(root_name.strip_prefix(r"\\?\").unwrap_or(&root_name));
    if copies
        .iter()
        .any(|(_, project, _)| named(project, &root_key))
    {
        return Ok(base.to_path_buf());
    }
    copies.sort_by_key(|(modified, _, _)| std::cmp::Reverse(*modified));
    let mut refusal = None;
    for (_, project, file) in &copies {
        match started_inside(project, file, &root) {
            Ok(folder) if folder == root => return Ok(base.to_path_buf()),
            Ok(folder) => return Ok(folder),
            Err(refused) => refusal = refusal.or(Some(refused)),
        }
    }
    Err(refusal.unwrap_or(ClaudeFolderRefusal::NotRecorded))
}

/// The folder one copy of a conversation started in, with links resolved,
/// when it is `root` or inside it.
fn started_inside(
    project: &Path,
    file: &Path,
    root: &Path,
) -> Result<PathBuf, ClaudeFolderRefusal> {
    let recorded = started_in(project, file).ok_or(ClaudeFolderRefusal::Unknown)?;
    let Some(folder) = recorded.canonicalize().ok().filter(|path| path.is_dir()) else {
        return Err(ClaudeFolderRefusal::Missing(recorded));
    };
    if !folder.starts_with(root) {
        return Err(ClaudeFolderRefusal::Outside(recorded));
    }
    // Claude records the folder without links, so one in it now is newer than
    // the conversation. Comparing spellings instead would refuse a name that
    // the file system stores in another Unicode form.
    let linked = |path: &Path| {
        path.symlink_metadata()
            .is_ok_and(|entry| entry.is_symlink())
    };
    if recorded.ancestors().any(linked) {
        return Err(ClaudeFolderRefusal::Moved(recorded));
    }
    Ok(folder)
}

/// The folder a conversation started in, as its records name it. They follow
/// a `cd`, and the project folder's name can stand for several folders, so
/// only a recorded folder with exactly that name counts.
fn started_in(project: &Path, file: &Path) -> Option<PathBuf> {
    bounded_prefix(file, MAX_SESSION_BYTES)?
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|record| {
            let folder = record.get("cwd")?.as_str()?;
            named(project, &claude_project_key(folder)).then(|| PathBuf::from(folder))
        })
        .filter(|folder| folder.is_absolute())
}

fn named(project: &Path, key: &str) -> bool {
    project.file_name().is_some_and(|name| name == key)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const ID: &str = "019a4c2e-7d3b-7f00-9c11-conversation";

    struct Fixture {
        _root: tempfile::TempDir,
        root: PathBuf,
        projects: PathBuf,
        base: PathBuf,
    }

    impl Fixture {
        fn new() -> Self {
            let temporary = tempfile::tempdir().unwrap();
            let root = temporary.path().canonicalize().unwrap();
            let (projects, base) = (root.join("claude/projects"), root.join("repo"));
            fs::create_dir_all(&projects).unwrap();
            fs::create_dir_all(base.join("packages/app")).unwrap();
            Self {
                _root: temporary,
                root,
                projects,
                base,
            }
        }

        /// A conversation as Claude writes it: started in `start`, and gone on
        /// in `later` after a `cd`.
        fn record(&self, start: &Path, later: &Path) -> PathBuf {
            let project = self
                .projects
                .join(claude_project_key(start.to_str().unwrap()));
            fs::create_dir_all(&project).unwrap();
            let file = project.join(format!("{ID}.jsonl"));
            let records = [
                serde_json::json!({"type": "queue-operation", "sessionId": ID}),
                serde_json::json!({"type": "user", "cwd": later, "sessionId": ID}),
                serde_json::json!({"type": "user", "cwd": start, "sessionId": ID}),
            ];
            fs::write(&file, records.map(|record| format!("{record}\n")).concat()).unwrap();
            file
        }

        fn folder(&self) -> Result<PathBuf, ClaudeFolderRefusal> {
            claude_conversation_folder(&self.projects, ID, &self.base)
        }
    }

    #[test]
    fn a_conversation_goes_on_in_the_folder_it_started_in() {
        let on = Fixture::new();
        let started = on.base.join("packages/app");
        on.record(&started, &on.base);
        assert_eq!(on.folder(), Ok(started));
    }

    #[test]
    fn a_conversation_of_the_asked_folder_stays_there() {
        let on = Fixture::new();
        on.record(&on.base, &on.base.join("packages/app"));
        assert_eq!(on.folder(), Ok(on.base.clone()));
        // Also when a newer copy started further down.
        let newer = on.record(&on.base.join("packages/app"), &on.base);
        fs::File::options()
            .append(true)
            .open(newer)
            .unwrap()
            .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(60))
            .unwrap();
        assert_eq!(on.folder(), Ok(on.base.clone()));
    }

    #[test]
    fn a_folder_that_is_not_inside_the_asked_one_is_refused() {
        let on = Fixture::new();
        // A sibling that only shares the start of the name.
        let sibling = on.root.join("repo-other");
        fs::create_dir(&sibling).unwrap();
        on.record(&sibling, &on.base);
        assert_eq!(on.folder(), Err(ClaudeFolderRefusal::Outside(sibling)));
        assert_eq!(
            claude_conversation_folder(&on.projects, ID, &on.base.join("packages")),
            Err(ClaudeFolderRefusal::Outside(on.root.join("repo-other")))
        );
    }

    #[test]
    fn a_folder_that_is_gone_or_was_never_named_is_refused() {
        let on = Fixture::new();
        assert_eq!(on.folder(), Err(ClaudeFolderRefusal::NotRecorded));
        assert_eq!(
            claude_conversation_folder(&on.projects, "../escape", &on.base),
            Err(ClaudeFolderRefusal::NotRecorded)
        );
        let started = on.base.join("packages/app");
        let file = on.record(&started, &on.base);
        fs::remove_dir(&started).unwrap();
        assert_eq!(
            on.folder(),
            Err(ClaudeFolderRefusal::Missing(started.clone()))
        );
        // A file in its place is no folder either.
        fs::write(&started, "").unwrap();
        assert_eq!(on.folder(), Err(ClaudeFolderRefusal::Missing(started)));
        fs::write(&file, "{\"type\":\"user\"}\n").unwrap();
        assert_eq!(on.folder(), Err(ClaudeFolderRefusal::Unknown));
    }

    #[cfg(unix)]
    #[test]
    fn links_are_resolved_before_a_folder_counts_as_inside() {
        let on = Fixture::new();
        let started = on.base.join("packages/app");
        on.record(&started, &on.base);
        fs::remove_dir(&started).unwrap();
        // Replaced by a link that leaves the project, then by one that stays.
        let outside = on.root.join("outside");
        fs::create_dir(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, &started).unwrap();
        assert_eq!(
            on.folder(),
            Err(ClaudeFolderRefusal::Outside(started.clone()))
        );
        fs::remove_file(&started).unwrap();
        std::os::unix::fs::symlink(&on.base, &started).unwrap();
        assert_eq!(on.folder(), Err(ClaudeFolderRefusal::Moved(started)));
        // The asked folder itself may be reached through a link.
        let started = on.base.join("packages");
        fs::remove_file(on.base.join("packages/app")).unwrap();
        fs::remove_dir_all(&on.projects).unwrap();
        on.record(&started, &on.base);
        let link = on.root.join("link");
        std::os::unix::fs::symlink(&on.base, &link).unwrap();
        assert_eq!(
            claude_conversation_folder(&on.projects, ID, &link),
            Ok(started)
        );
    }

    #[test]
    fn keys_match_claudes_own_for_symbols_unicode_and_long_paths() {
        assert_eq!(claude_project_key("/srv/my_app v2.0"), "-srv-my-app-v2-0");
        assert_eq!(claude_project_key("/project/🧠"), "-project---");
        assert_eq!(
            claude_project_key(&format!("/{}", "a".repeat(201))),
            format!("-{}-85qkr6", "a".repeat(199))
        );
    }
}
