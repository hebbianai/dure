//! What this device shows of the messages a host serves (contract D0, 8.3):
//! only a message whose author signed exactly what is served, at an entry
//! of the membership log this device follows, with a device that author
//! certified. Every other one is dropped and counted, never shown, also
//! briefly.

use dure_team::conversation::{Conversation, Message};
use dure_team::identity::{MessageName, Place, RootName, Trust};

use super::client::{ClientError, DeviceClient, Failed};
use super::record::Kept;

/// The messages of one page that may be shown, and how many were not.
#[derive(Debug, Default, PartialEq)]
pub struct Checked {
    pub shown: Vec<Message>,
    pub dropped: usize,
}

impl DeviceClient {
    /// Checks the messages of a page of `conversation`, as this app holds
    /// it. For the replies of a thread, `root` is the message the thread
    /// began with: a reply whose root is not given is not shown.
    pub fn check_messages(
        &self,
        kept: &Kept,
        conversation: &Conversation,
        messages: Vec<Message>,
        root: Option<&Message>,
    ) -> Result<Checked, Failed> {
        let Some(place) = Place::of(conversation) else {
            // A conversation of a kind or with parties that contradict each
            // other: nothing in it names anyone.
            return Ok(Checked {
                shown: Vec::new(),
                dropped: messages.len(),
            });
        };
        // A message that names an entry beyond the log: the log is read
        // first, and what it does not reach is not shown.
        let followed = self.followed(kept)?;
        let beyond = {
            let head = lock(&followed).log_head();
            messages.iter().any(|message| {
                message
                    .signed
                    .as_ref()
                    .is_some_and(|signed| signed.log.seq > head)
            })
        };
        if beyond {
            self.follow(kept)?;
        }

        let joined = kept.joined();
        let keys = self.organizations.keys(kept).map_err(ClientError::from)?;
        let followed = lock(&followed);
        let trust = Trust {
            organization: &joined.organization,
            root_key: &joined.root_key,
            log: &followed.log,
            keys: &keys,
        };
        let root = root.map(RootName::of);
        let mut checked = Checked::default();
        for message in messages {
            let signed_by_its_author = MessageName::of(&message).is_some_and(|name| {
                message
                    .written(&name, place, root.as_ref())
                    .and_then(|(written, signature)| {
                        trust.message(&followed.devices, &written, signature).ok()
                    })
                    .is_some_and(|author| author.principal == message.author)
            });
            if signed_by_its_author {
                checked.shown.push(message);
            } else {
                checked.dropped += 1;
            }
        }
        Ok(checked)
    }
}

fn lock<T>(mutex: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(test)]
#[path = "messages_tests.rs"]
mod tests;
