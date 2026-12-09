//! What a window reads of an organization (contract D0 8.3): the
//! conversations the person may read, and the messages of a conversation or
//! of a thread, each checked before anything of it is shown.
//!
//! What a conversation is, its kind, visibility and parties, is the host's
//! word, kept from what the host listed. A message's signature binds where
//! its author wrote it, so that word cannot make a message show in another
//! place: a host that misstates it only keeps messages from showing.

use std::collections::HashMap;

use dure_team::conversation::{Conversation, Message, Range};
use dure_team::host::{Answer, Listed, MessagePage, Query};
use dure_team::id::{Action, ResourceId};
use dure_team::resource::ResourceRef;

use dure_team::identity::Use;

use super::client::{Answered, ClientError, DeviceClient, Failed};
use super::lock;
use super::messages::{Checked, Shown};
use super::record::Kept;

/// The most conversations the app keeps the host's word on, for each
/// organization. Past it, one it kept goes for each it learns.
const MAX_CONVERSATIONS: usize = 4096;

/// The conversations asked for at a time to find one the app does not know.
const CONVERSATION_PAGE: usize = 200;

/// The most pages read to find one conversation.
const MAX_CONVERSATION_PAGES: usize = 20;

/// What the host lists the conversations with, and the features asked.
const READ: &str = "conversations.read.v1";
const THREADS: &str = "threads.v1";
const SIGNATURES: &str = "signatures.v1";

/// The conversations the app knows, for each organization by record id.
pub(super) type Conversations = HashMap<String, HashMap<ResourceId, Conversation>>;

/// A page of the conversations the person may read.
#[derive(Debug, PartialEq)]
pub struct ConversationsRead {
    pub items: Vec<Listed>,
    pub next: Option<ResourceId>,
}

/// A page of messages, as the person may see it.
#[derive(Debug, PartialEq)]
pub struct MessagesRead {
    pub checked: Checked,
    /// More messages lie beyond the page, in the direction asked.
    pub more: bool,
    /// For a thread: whether the person follows it.
    pub following: Option<bool>,
}

impl DeviceClient {
    /// The conversations the person may read, after `after`, as the host
    /// lists them. Each is kept, for the messages read there.
    pub fn conversations(
        &self,
        kept: &Kept,
        after: Option<ResourceId>,
        limit: usize,
    ) -> Result<Answered<ConversationsRead>, Failed> {
        let answered =
            self.query::<Answer>(kept, &[READ], &Query::Conversations { after, limit })?;
        match answered.document {
            Answer::Conversations { items, next, .. } => {
                self.keep_conversations(kept, items.iter().map(|listed| &listed.conversation));
                Ok(Answered {
                    document: ConversationsRead { items, next },
                    key_use: answered.key_use,
                })
            }
            _ => Err(not_an_answer(answered.key_use)),
        }
    }

    /// The top-level messages of `conversation`, checked.
    pub fn timeline(
        &self,
        kept: &Kept,
        conversation: &ResourceId,
        range: Range,
        limit: usize,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let query = Query::Timeline {
            conversation: conversation.clone(),
            range,
            limit,
        };
        let page = self.messages(kept, &[READ, SIGNATURES], &query)?;
        let (place, listed) = self.conversation(kept, conversation)?;
        let mut read = self.checked(kept, place, page, None)?;
        read.key_use = most_telling(read.key_use, listed);
        Ok(read)
    }

    /// The replies to message `root` of `conversation`, checked under that
    /// message, which is checked first. Under a root that does not hold, no
    /// reply is shown.
    pub fn thread(
        &self,
        kept: &Kept,
        conversation: &ResourceId,
        root: u64,
        range: Range,
        limit: usize,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let query = Query::Thread {
            conversation: conversation.clone(),
            root,
            range,
            limit,
        };
        let page = self.messages(kept, &[READ, THREADS, SIGNATURES], &query)?;
        let (place, listed) = self.conversation(kept, conversation)?;
        let (root, fetched) = match &place {
            Some(place) => self.root(kept, place, root)?,
            None => (None, None),
        };
        // Nothing to check the replies under: none is shown.
        let place = place.filter(|_| root.is_some());
        let mut read = self.checked(kept, place, page, root.as_ref())?;
        read.key_use = most_telling(most_telling(read.key_use, listed), fetched);
        Ok(read)
    }

    /// The conversation `id`, as the host listed it: from what the app
    /// keeps, or else from the host's list, read until it is found. `None`
    /// when the host does not list it. With what the host's count said, when
    /// it was asked.
    pub(super) fn conversation(
        &self,
        kept: &Kept,
        id: &ResourceId,
    ) -> Result<(Option<Conversation>, Option<Use>), Failed> {
        if let Some(conversation) = self.kept_conversation(kept, id) {
            return Ok((Some(conversation), None));
        }
        let mut after = None;
        let mut key_use = None;
        for _ in 0..MAX_CONVERSATION_PAGES {
            let page = self.conversations(kept, after, CONVERSATION_PAGE)?;
            key_use = Some(most_telling(page.key_use, key_use));
            let found = page
                .document
                .items
                .into_iter()
                .map(|listed| listed.conversation)
                .find(|conversation| &conversation.id == id);
            if found.is_some() {
                return Ok((found, key_use));
            }
            match page.document.next {
                Some(next) => after = Some(next),
                None => break,
            }
        }
        Ok((None, key_use))
    }

    /// Message `seq` of `conversation`, when it begins a thread there and
    /// is shown: a person signed it, or it is an agent's. With what the
    /// host's count said, when it was asked.
    pub(super) fn root(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        seq: u64,
    ) -> Result<(Option<Message>, Option<Use>), Failed> {
        let Some(before) = seq.checked_sub(1) else {
            return Ok((None, None));
        };
        let query = Query::Timeline {
            conversation: conversation.id.clone(),
            range: Range::After(before),
            limit: 1,
        };
        let page = self.messages(kept, &[READ, SIGNATURES], &query)?;
        let key_use = page.key_use;
        let candidate = page.document.messages.into_iter().next().filter(|message| {
            message.seq == seq
                && message.thread_root.is_none()
                && message.conversation == conversation.id
        });
        let root = match candidate {
            Some(message) => self
                .check_messages(kept, conversation, vec![message], None)?
                .shown
                .into_iter()
                .next()
                .map(|shown| match shown {
                    Shown::Signed { message, .. } | Shown::Agent { message } => message,
                }),
            None => None,
        };
        Ok((root, Some(key_use)))
    }

    /// What the person may do on `resource`, as the host says.
    pub fn granted(
        &self,
        kept: &Kept,
        resource: ResourceRef,
    ) -> Result<Answered<Vec<Action>>, Failed> {
        let answered = self.query::<Answer>(kept, &[], &Query::Granted { resource })?;
        match answered.document {
            Answer::Granted(actions) => Ok(Answered {
                document: actions,
                key_use: answered.key_use,
            }),
            _ => Err(not_an_answer(answered.key_use)),
        }
    }

    /// A page of messages the host answers `query` with.
    fn messages(
        &self,
        kept: &Kept,
        requires: &[&str],
        query: &Query,
    ) -> Result<Answered<MessagePage>, Failed> {
        let answered = self.query::<Answer>(kept, requires, query)?;
        match answered.document {
            Answer::Messages(page) => Ok(Answered {
                document: page,
                key_use: answered.key_use,
            }),
            _ => Err(not_an_answer(answered.key_use)),
        }
    }

    /// `page` as the person may see it in `conversation`. In one the host
    /// does not list, nothing is shown.
    fn checked(
        &self,
        kept: &Kept,
        conversation: Option<Conversation>,
        page: Answered<MessagePage>,
        root: Option<&Message>,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let MessagePage {
            messages,
            more,
            following,
        } = page.document;
        let checked = match conversation {
            Some(conversation) => self.check_messages(kept, &conversation, messages, root)?,
            None => Checked {
                dropped: messages.len(),
                ..Checked::default()
            },
        };
        Ok(Answered {
            document: MessagesRead {
                checked,
                more,
                following,
            },
            key_use: page.key_use,
        })
    }

    fn kept_conversation(&self, kept: &Kept, id: &ResourceId) -> Option<Conversation> {
        lock(&self.home.conversations)
            .get(kept.id())
            .and_then(|known| known.get(id))
            .cloned()
    }

    fn keep_conversations<'c>(
        &self,
        kept: &Kept,
        listed: impl IntoIterator<Item = &'c Conversation>,
    ) {
        let mut all = lock(&self.home.conversations);
        let known = all.entry(kept.id().to_string()).or_default();
        for conversation in listed {
            if known.len() >= MAX_CONVERSATIONS && !known.contains_key(&conversation.id) {
                let any = known.keys().next().cloned();
                if let Some(any) = any {
                    known.remove(&any);
                }
            }
            known.insert(conversation.id.clone(), conversation.clone());
        }
    }
}

/// Of what the host's counts said over several calls, what the person must
/// be told: that the key was used elsewhere above all.
fn most_telling(said: Use, also: Option<Use>) -> Use {
    match (said, also) {
        (Use::Elsewhere, _) | (_, Some(Use::Elsewhere)) => Use::Elsewhere,
        (Use::HostWentBack, _) | (_, Some(Use::HostWentBack)) => Use::HostWentBack,
        _ => Use::Own,
    }
}

/// An answer of another kind than the one asked for.
fn not_an_answer(key_use: Use) -> Failed {
    Failed {
        error: ClientError::Frame,
        key_use: Some(key_use),
    }
}

#[cfg(test)]
#[path = "reading_tests.rs"]
mod tests;
