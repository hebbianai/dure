//! What the person's accounts share and an account was left without, in the
//! backend's log. The app readies accounts
//! with the same library and knows nothing of this log.

use dure_provider_profile::left_undone::{self, LeftUndone};
use dure_provider_profile::regenerated_copy::{self, SetAside};

use crate::backend_log::event::{
    Event, ProviderCopy, SharedByAccounts, account_copy_set_aside, account_sharing_left,
};
use crate::backend_log::record_once_open;

/// What is left undone, and a provider's copy set aside, from now on, for all
/// of this process.
pub(crate) fn record_left_undone() {
    left_undone::report_to(|undone| record_once_open(event_of(undone)));
    regenerated_copy::report_to(|copy| record_once_open(set_aside_event(copy)));
}

fn set_aside_event(copy: SetAside) -> Event {
    account_copy_set_aside(match copy {
        SetAside::CodexSystemSkills => ProviderCopy::CodexSystemSkills,
        SetAside::CodexSessionIndex => ProviderCopy::CodexSessionIndex,
    })
}

fn event_of(undone: LeftUndone) -> Event {
    account_sharing_left(match undone {
        LeftUndone::ClaudeSettings => SharedByAccounts::ClaudeSettings,
        LeftUndone::NewAccountConversations => SharedByAccounts::NewAccountConversations,
        LeftUndone::Conversations => SharedByAccounts::Conversations,
        LeftUndone::ConversationFolder => SharedByAccounts::ConversationFolder,
        LeftUndone::ConversationProjects => SharedByAccounts::ConversationProjects,
    })
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_says_what_an_account_was_left_without() {
        let left = event_of(LeftUndone::ConversationFolder);
        assert_eq!(left.name(), "account_sharing_left");
        assert_eq!(left.field("what"), Some(&"conversation_folder".into()));
    }

    #[test]
    fn the_log_says_which_copy_an_account_had_set_aside() {
        let set_aside = set_aside_event(SetAside::CodexSystemSkills);
        assert_eq!(set_aside.name(), "account_copy_set_aside");
        assert_eq!(set_aside.field("what"), Some(&"codex_system_skills".into()));
    }

    #[test]
    fn the_log_identifies_a_split_codex_session_index_without_its_path() {
        let set_aside = set_aside_event(SetAside::CodexSessionIndex);
        assert_eq!(set_aside.name(), "account_copy_set_aside");
        assert_eq!(set_aside.field("what"), Some(&"codex_session_index".into()));
    }
}
