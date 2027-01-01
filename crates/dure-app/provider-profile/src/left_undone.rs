//! What the person's accounts share and an account was left without, while what
//! it was readied for went on. For the process this runs in.
//!
//! The backend keeps a log that holds no text from run time (#2570). It is told
//! which one it was, of a closed list, and never the error. Any other process
//! prints it with the error's code.

use std::sync::OnceLock;

/// What was left as it is.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LeftUndone {
    /// The Claude settings that the person's accounts share: for all of them, or
    /// for one whose file was locked or can't be read.
    ClaudeSettings,
    /// Sharing the person's conversations with a new account, which keeps its
    /// own, as on another disk.
    NewAccountConversations,
    /// Sharing the account's conversations, which something had interrupted.
    Conversations,
    /// Making the shared folder again that the account's link names.
    ConversationFolder,
    /// Telling the other accounts which projects a conversation belongs to.
    ConversationProjects,
}

impl LeftUndone {
    fn words(self) -> &'static str {
        match self {
            Self::ClaudeSettings => "claude shared state convergence skipped",
            Self::NewAccountConversations => "a new account keeps its own conversations",
            Self::Conversations => "shared conversations are not finished",
            Self::ConversationFolder => "a shared folder is missing",
            Self::ConversationProjects => "a conversation's project is unknown to another account",
        }
    }
}

static REPORTER: OnceLock<fn(LeftUndone)> = OnceLock::new();

/// From now on what is left undone in this process goes to `reporter` and is
/// not printed. The first one stays.
pub fn report_to(reporter: fn(LeftUndone)) {
    let _ = REPORTER.set(reporter);
}

/// `error` is one of this crate's: its code, a colon and a message.
#[allow(clippy::print_stderr)]
pub(crate) fn report(undone: LeftUndone, error: &str) {
    #[cfg(test)]
    REPORTED.with_borrow_mut(|reported| reported.push(undone));
    match REPORTER.get() {
        Some(reporter) => reporter(undone),
        None => {
            let code = error.split_once(':').map_or(error, |(code, _)| code);
            eprintln!("{}: {code}", undone.words());
        }
    }
}

#[cfg(test)]
thread_local! {
    static REPORTED: std::cell::RefCell<Vec<LeftUndone>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

/// What this test's thread left undone since it last asked.
#[cfg(test)]
pub(crate) fn take_reported() -> Vec<LeftUndone> {
    REPORTED.take()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_settings_that_stay_as_they_are_are_reported() {
        let root = tempfile::tempdir().unwrap();
        let accounts = root.path().join("accounts");
        crate::converge_default_claude_state(root.path(), root.path());
        assert_eq!(
            take_reported(),
            [],
            "without accounts there is nothing to share"
        );

        std::fs::write(&accounts, "no folder").unwrap();
        crate::converge_default_claude_state(root.path(), root.path());
        assert_eq!(take_reported(), [LeftUndone::ClaudeSettings]);
    }
}
