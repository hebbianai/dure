//! The folder Claude keeps one project's conversations in, and the one a
//! conversation started in.

use crate::{MAX_SESSION_BYTES, bounded_prefix, find_claude_conversation, safe_id};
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

/// The folder `conversation_id` started in, as Claude's own record names it.
/// Records follow a `cd`, and a project folder's name can stand for several
/// folders, so only a recorded folder with exactly that name counts.
#[must_use]
pub fn claude_conversation_folder(projects: &Path, conversation_id: &str) -> Option<PathBuf> {
    if !safe_id(conversation_id) {
        return None;
    }
    let (project, file) = find_claude_conversation(projects, conversation_id)?;
    let key = project.file_name()?.to_str()?;
    bounded_prefix(&file, MAX_SESSION_BYTES)?
        .lines()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .find_map(|record| {
            let folder = record.get("cwd")?.as_str()?;
            (claude_project_key(folder) == key).then(|| PathBuf::from(folder))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_conversation_names_the_folder_it_started_in() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join(claude_project_key("/work/dure/app"));
        std::fs::create_dir(&project).unwrap();
        let file = project.join("conversation-1.jsonl");
        // Claude went on elsewhere after a `cd`, and its first record has none.
        let after_cd = "{\"type\":\"summary\"}\n{\"cwd\":\"/work/dure\"}\n";
        std::fs::write(&file, format!("{after_cd}{{\"cwd\":\"/work/dure/app\"}}\n")).unwrap();
        let folder = |id| claude_conversation_folder(root.path(), id);
        assert_eq!(folder("conversation-1"), Some("/work/dure/app".into()));
        assert_eq!(folder("conversation-2"), None);
        assert_eq!(folder("../conversation-1"), None);
        std::fs::write(&file, after_cd).unwrap();
        assert_eq!(folder("conversation-1"), None);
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
