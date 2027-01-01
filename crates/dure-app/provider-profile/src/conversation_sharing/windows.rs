mod common;
pub use common::*;

use crate::platform::multiple_accounts_of;
use std::path::Path;

pub fn own_conversations(
    provider: &str,
    home: &Path,
    account: &Path,
) -> Result<Option<OwnConversations>, String> {
    if account != home && keeps_conversations_in_accounts(provider) {
        multiple_accounts_of(provider)?;
    }
    Ok(None)
}

pub fn check_shareable(
    provider: &str,
    _home: &Path,
    _accounts: &[&Path],
    _moving: Option<&str>,
) -> Result<(), Refusal> {
    Ok(multiple_accounts_of(provider)?)
}

/// A provider that can have several accounts on Windows finds every
/// conversation from each of them, so there is nothing to share.
pub fn share_conversations(provider: &str, _home: &Path, _account: &Path) -> Result<(), String> {
    multiple_accounts_of(provider)
}

pub fn introduce_projects(provider: &str, _home: &Path, _account: &Path) {
    if let Err(refused) = multiple_accounts_of(provider) {
        crate::left_undone::report(
            crate::left_undone::LeftUndone::ConversationProjects,
            &refused,
        );
    }
}

pub fn has_conversation(provider: &str, root: &Path, conversation: &str) -> bool {
    folders_of(provider).is_some_and(|folders| {
        std::fs::read_dir(root.join(folders.state).join(folders.databases)).is_ok_and(
            |mut entries| {
                entries.any(|entry| {
                    entry.is_ok_and(|entry| {
                        entry.file_name().to_str().is_some_and(|name| {
                            let group = name.split_once('.').filter(|(id, _)| !id.is_empty());
                            group.map_or(name, |(id, _)| id) == conversation
                        })
                    })
                })
            },
        )
    })
}

// A leftover name alone does not mean the conversation is still open.
// Windows has a single kind of file lock. Closing the handle releases it.
fn is_held(path: &Path) -> bool {
    use fs2::FileExt;
    use std::fs::OpenOptions;
    match dure_private_files::open_without_following(
        path,
        OpenOptions::new().read(true).write(true),
    ) {
        Ok(file) => file.try_lock_exclusive().is_err(),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}
