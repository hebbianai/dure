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
use dure_team::id::{Action, PrincipalId, ResourceId};
use dure_team::policy::MAX_PAGE;
use dure_team::resource::ResourceRef;

use dure_team::identity::Use;

use super::client::{Answered, ClientError, DeviceClient, Failed};
use super::lock;
use super::messages::{Checked, Shown};
use super::record::Kept;

/// The most conversations the app keeps the host's word on, for each
/// organization. Past it, one it kept goes for each it learns.
const MAX_CONVERSATIONS: usize = 4096;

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
    /// Items past what the page may hold, not kept.
    pub dropped: usize,
    /// A conversation this app holds was listed as another place: its kind,
    /// visibility or parties changed. The app keeps what it held.
    pub conflict: bool,
}

/// A page of messages, as the person may see it.
#[derive(Debug, PartialEq)]
pub struct MessagesRead {
    /// The conversation as this app checked the page in it: its place.
    pub place: Conversation,
    /// For a thread: the message its replies were checked under, as it is
    /// checked itself. A window draws the replies under this one.
    pub root: Option<RootShown>,
    pub checked: Checked,
    /// More messages lie beyond the page, in the direction asked.
    pub more: bool,
    /// For a thread: whether the person follows it.
    pub following: Option<bool>,
}

/// The message a thread's replies were checked under.
#[derive(Debug, PartialEq)]
pub enum RootShown {
    /// Checked as a message of the timeline: a person's signed, or an
    /// agent's.
    Checked(Box<Shown>),
    /// It does not verify, or is deleted: its replies are its authors', and
    /// it shows only as whose message it was, and where.
    Unverified { seq: u64, author: PrincipalId },
}

impl DeviceClient {
    /// The conversations the person may read, after `after`, as the host
    /// lists them, at most `limit` and a page's worth. Each is kept, for the
    /// messages read there, unless the app holds it as another place.
    pub fn conversations(
        &self,
        kept: &Kept,
        after: Option<ResourceId>,
        limit: usize,
    ) -> Result<Answered<ConversationsRead>, Failed> {
        let answered =
            self.query::<Answer>(kept, &[READ], &Query::Conversations { after, limit })?;
        match answered.document {
            Answer::Conversations {
                mut items, next, ..
            } => {
                let dropped = cut(&mut items, limit);
                let conflict =
                    self.keep_conversations(kept, items.iter().map(|listed| &listed.conversation));
                Ok(Answered {
                    document: ConversationsRead {
                        items,
                        next,
                        dropped,
                        conflict,
                    },
                    key_use: answered.key_use,
                })
            }
            _ => Err(not_an_answer(answered.key_use)),
        }
    }

    /// The top-level messages of `conversation`, checked. One the app was
    /// not listed is not read: the window lists the conversations first.
    pub fn timeline(
        &self,
        kept: &Kept,
        conversation: &ResourceId,
        range: Range,
        limit: usize,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let place = self.conversation(kept, conversation)?;
        let query = Query::Timeline {
            conversation: conversation.clone(),
            range,
            limit,
        };
        let page = self.messages(kept, &[READ, SIGNATURES], &query)?;
        let said = page.key_use;
        self.checked(kept, place, page, limit, Under::Top)
            .map_err(|failed| told_too(failed, said))
    }

    /// The replies to message `root` of `conversation`, each checked under
    /// that message's name, and the message itself as it is checked: the
    /// window draws the replies under it. Without a message there, no reply
    /// is shown.
    pub fn thread(
        &self,
        kept: &Kept,
        conversation: &ResourceId,
        root: u64,
        range: Range,
        limit: usize,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let place = self.conversation(kept, conversation)?;
        let query = Query::Thread {
            conversation: conversation.clone(),
            root,
            range,
            limit,
        };
        let page = self.messages(kept, &[READ, THREADS, SIGNATURES], &query)?;
        let said = page.key_use;
        let (root, fetched) = self
            .root(kept, &place, root)
            .map_err(|failed| told_too(failed, said))?;
        let said = most_telling(said, fetched);
        let root_shown = match &root {
            Some(root) => Some(
                self.root_shown(kept, &place, root)
                    .map_err(|failed| told_too(failed, said))?,
            ),
            None => None,
        };
        let mut read = self
            .checked(kept, place, page, limit, Under::Thread(root.as_ref()))
            .map_err(|failed| told_too(failed, said))?;
        read.document.root = root_shown;
        read.key_use = most_telling(read.key_use, Some(said));
        Ok(read)
    }

    /// The conversation `id`, as the host listed it to this app. The app does
    /// not search the host's list for one it was not shown: a window lists
    /// the conversations, page by page, first.
    pub(super) fn conversation(
        &self,
        kept: &Kept,
        id: &ResourceId,
    ) -> Result<Conversation, Failed> {
        self.kept_conversation(kept, id)
            .ok_or_else(|| ClientError::UnknownConversation.into())
    }

    /// Message `seq` of `conversation`, when it begins a thread there. With
    /// what the host's count said, when it was asked.
    ///
    /// The replies are checked by its name, which no host can make another
    /// message's for a reply's signature. Its number is the host's: so it is
    /// returned to the window as checked, and the window draws the replies
    /// under it, not under what it holds at that number.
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
        Ok((candidate, Some(key_use)))
    }

    /// `root` as a window is shown it: checked as a timeline message, or
    /// only as whose message it was, and where.
    fn root_shown(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        root: &Message,
    ) -> Result<RootShown, Failed> {
        let checked = self.check_messages(kept, conversation, vec![root.clone()], None)?;
        Ok(match checked.shown.into_iter().next() {
            Some(shown) => RootShown::Checked(Box::new(shown)),
            None => RootShown::Unverified {
                seq: root.seq,
                author: root.author.clone(),
            },
        })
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

    /// The messages the host answers a timeline or thread `query` with.
    pub(super) fn messages_page(
        &self,
        kept: &Kept,
        query: &Query,
    ) -> Result<Answered<Vec<Message>>, Failed> {
        let requires: &[&str] = match query {
            Query::Thread { .. } => &[READ, THREADS, SIGNATURES],
            _ => &[READ, SIGNATURES],
        };
        let page = self.messages(kept, requires, query)?;
        Ok(Answered {
            document: page.document.messages,
            key_use: page.key_use,
        })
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

    /// `page` as the person may see it in `conversation`, at most `limit`
    /// messages and a page's worth: the rest are dropped.
    fn checked(
        &self,
        kept: &Kept,
        conversation: Conversation,
        page: Answered<MessagePage>,
        limit: usize,
        under: Under<'_>,
    ) -> Result<Answered<MessagesRead>, Failed> {
        let MessagePage {
            mut messages,
            more,
            following,
        } = page.document;
        let past = cut(&mut messages, limit);
        let mut checked = match under {
            Under::Top => self.check_messages(kept, &conversation, messages, None)?,
            Under::Thread(Some(root)) => {
                self.check_messages(kept, &conversation, messages, Some(root))?
            }
            // Nothing to check the replies under: none is shown.
            Under::Thread(None) => Checked {
                dropped: messages.len(),
                ..Checked::default()
            },
        };
        checked.dropped += past;
        let key_use = most_telling(page.key_use, checked.key_use);
        Ok(Answered {
            document: MessagesRead {
                place: conversation,
                root: None,
                checked,
                more,
                following,
            },
            key_use,
        })
    }

    fn kept_conversation(&self, kept: &Kept, id: &ResourceId) -> Option<Conversation> {
        lock(&self.home.conversations)
            .get(kept.id())
            .and_then(|known| known.get(id))
            .cloned()
    }

    /// Keeps what makes the place of each of `listed`. One this app holds
    /// as another place is a fault: it keeps what it held, and says so.
    pub(super) fn keep_conversations<'c>(
        &self,
        kept: &Kept,
        listed: impl IntoIterator<Item = &'c Conversation>,
    ) -> bool {
        let mut all = lock(&self.home.conversations);
        let known = all.entry(kept.id().to_string()).or_default();
        let mut conflict = false;
        for conversation in listed {
            if let Some(held) = known.get(&conversation.id) {
                if !same_place(held, conversation) {
                    conflict = true;
                    continue;
                }
            }
            // Only what makes its place: a name can be as long as a page.
            let conversation = Conversation {
                name: None,
                ..conversation.clone()
            };
            if known.len() >= MAX_CONVERSATIONS && !known.contains_key(&conversation.id) {
                let any = known.keys().next().cloned();
                if let Some(any) = any {
                    known.remove(&any);
                }
            }
            known.insert(conversation.id.clone(), conversation);
        }
        conflict
    }
}

/// Whether two are the same place: kind, visibility and parties.
fn same_place(held: &Conversation, listed: &Conversation) -> bool {
    held.kind == listed.kind
        && held.visibility == listed.visibility
        && held.parties == listed.parties
}

/// What a page's messages are: the conversation's top, or the replies under
/// a thread's root, when there is one.
#[derive(Clone, Copy)]
enum Under<'a> {
    Top,
    Thread(Option<&'a Message>),
}

/// Keeps at most `limit` of `items`, and no more than a page holds. Says how
/// many it let go.
fn cut<T>(items: &mut Vec<T>, limit: usize) -> usize {
    let most = limit.clamp(1, MAX_PAGE);
    let past = items.len().saturating_sub(most);
    items.truncate(most);
    past
}

/// Of what the host's counts said over several calls, what the person must
/// be told: that the key was used elsewhere above all.
pub(super) fn most_telling(said: Use, also: Option<Use>) -> Use {
    match (said, also) {
        (Use::Elsewhere, _) | (_, Some(Use::Elsewhere)) => Use::Elsewhere,
        (Use::HostWentBack, _) | (_, Some(Use::HostWentBack)) => Use::HostWentBack,
        _ => Use::Own,
    }
}

/// What the host's counts said so far, with what one more call said.
pub(super) fn heard(said: Option<Use>, also: Option<Use>) -> Option<Use> {
    match (said, also) {
        (Some(said), also) => Some(most_telling(said, also)),
        (None, also) => also,
    }
}

/// A call that failed after an earlier one of the same read said `said`.
pub(super) fn told_too(failed: Failed, said: Use) -> Failed {
    Failed {
        key_use: Some(most_telling(said, failed.key_use)),
        ..failed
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
