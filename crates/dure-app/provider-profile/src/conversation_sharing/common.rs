use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};

/// What a refusal before the change is about, as data beside its sentence.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum RefusalFact {
    /// Bytes the copies need free, and what is.
    Room { needed: u64, free: u64 },
    /// The conversation that two folders have different content of.
    Conversation(String),
}

/// Why accounts can't share, as `code: sentence`.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Refusal {
    pub check: String,
    pub fact: Option<RefusalFact>,
}

impl From<String> for Refusal {
    fn from(check: String) -> Self {
        Self { check, fact: None }
    }
}

impl From<Refusal> for String {
    fn from(refusal: Refusal) -> Self {
        refusal.check
    }
}

/// The refusal while a conversation of the account is open.
pub fn in_use() -> String {
    crate::typed_error(
        "account_conversations_in_use",
        "a conversation of this account is open, so its conversations can't be shared now; \
         close it and try again",
    )
}

/// What an account that doesn't share the person's conversations yet keeps
/// to itself once it does.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OwnConversations {
    /// The folder that will hold its own folders as they were.
    pub kept: PathBuf,
    /// How many files will be in that folder only, since the shared folder
    /// has others by their names. No conversation is ever among them.
    pub stays_behind: usize,
}

/// What a provider keeps per conversation, as a row of data. Each path is
/// inside the provider's state folder, and each entry in a folder is named by
/// its conversation.
pub(super) struct ConversationFolders {
    provider: &'static str,
    /// The provider's state folder, in an account's folder or the home.
    pub(super) state: &'static str,
    /// One lock file per conversation, held while a provider has it open.
    pub(super) locks: &'static str,
    /// The folders whose entries are copied when an account's own are shared.
    #[cfg(unix)]
    pub(super) records: &'static [&'static str],
    /// The one among them without which there is no conversation.
    pub(super) databases: &'static str,
    /// The records of the projects that conversations name, in an account's
    /// folder or the home. Never shared: each also says what is allowed there.
    #[cfg(unix)]
    pub(super) projects: &'static str,
}

/// agy (1.5.30 to 1.6.0) continues a conversation by its ID from its database
/// and its artifacts; `annotations` holds its title and read state. Its index
/// of summaries stays with each account: agy rebuilds it.
const CONVERSATION_FOLDERS: &[ConversationFolders] = &[ConversationFolders {
    provider: "antigravity",
    state: ".gemini/antigravity-cli",
    locks: "presence",
    #[cfg(unix)]
    records: &["brain", "annotations", "conversations"],
    databases: "conversations",
    #[cfg(unix)]
    projects: ".gemini/config/projects",
}];

pub(super) fn folders_of(provider: &str) -> Option<&'static ConversationFolders> {
    CONVERSATION_FOLDERS
        .iter()
        .find(|folders| folders.provider == provider)
}

/// Whether `provider` finds a conversation by the account folder it runs on.
pub fn keeps_conversations_in_accounts(provider: &str) -> bool {
    folders_of(provider).is_some()
}

/// The lock file of one conversation.
pub(super) fn lock_name(conversation: &OsStr) -> OsString {
    let mut name = conversation.to_os_string();
    name.push(".lock");
    name
}

/// Whether a provider has `conversation` open in `root`, an account's folder
/// or the home, by the lock the provider holds on it. The file alone says
/// nothing: it stays when its process is killed. One that can't be tried
/// counts as held.
pub fn conversation_is_open(provider: &str, root: &Path, conversation: &str) -> bool {
    folders_of(provider).is_some_and(|folders| {
        super::is_held(
            &root
                .join(folders.state)
                .join(folders.locks)
                .join(lock_name(OsStr::new(conversation))),
        )
    })
}
