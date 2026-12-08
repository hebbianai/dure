//! What a person's app does with a command before it sends it: it signs what
//! its person writes, over what the host showed it.

use dure_team::conversation::{Conversation, Message};
use dure_team::host::{Caller, Command, HostFacts, SignedDelete, SignedEdit, SignedPost};
use dure_team::id::ResourceId;
use dure_team::identity::{
    Content, Membership, MessageName, MessageSignature, Place, Version, Written,
};
use dure_team::memory::MemoryHost;

use super::keys::TestKeys;

/// `command` as the app of whoever sends it signs it, with the device key that
/// goes by `key`. What an app could not sign is left as it is, and so is what
/// has a signature already: the host says what is wrong with it.
pub fn sign(host: &MemoryHost, caller: &Caller, key: &str, mut command: Command) -> Command {
    let (Some(device), None) = (caller.device.clone(), &caller.acting) else {
        return command;
    };
    let app = App { host, key };
    let now_ms = caller.context.now_ms.unsigned_abs();
    match &mut command {
        Command::Post {
            conversation,
            thread,
            body,
            mentions,
            client_id,
            signed: signed @ None,
            ..
        } => {
            let name = MessageName {
                principal: caller.principal.clone(),
                device: device.clone(),
                client_id: client_id.clone(),
            };
            let root = thread.and_then(|seq| app.root(conversation, seq));
            let says = Content {
                sent_at_ms: now_ms,
                body,
                mentions,
            };
            *signed = app
                .signs(
                    conversation,
                    &name,
                    root,
                    Some(says),
                    Version::posted(device),
                )
                .map(|signature| SignedPost {
                    sent_at_ms: now_ms,
                    log: host.head(),
                    signature: signature.value,
                });
        }
        Command::Edit {
            conversation,
            seq,
            body,
            signed: signed @ None,
        } => {
            *signed = app.message(conversation, *seq).and_then(|message| {
                let version = Version {
                    revision: after(&message),
                    edited_at_ms: Some(now_ms),
                    ..Version::posted(device)
                };
                let says = Content {
                    sent_at_ms: message.sent_at_ms?,
                    body,
                    mentions: &message.mentions,
                };
                app.changes(&message, Some(says), version)
                    .map(|signature| SignedEdit {
                        revision: signature.version.revision,
                        edited_at_ms: now_ms,
                        log: host.head(),
                        signature: signature.value,
                    })
            });
        }
        Command::Delete {
            conversation,
            seq,
            signed: signed @ None,
        } => {
            *signed = app.message(conversation, *seq).and_then(|message| {
                let version = Version {
                    revision: after(&message),
                    deleted_at_ms: Some(now_ms),
                    ..Version::posted(device)
                };
                app.changes(&message, None, version)
                    .map(|signature| SignedDelete {
                        revision: signature.version.revision,
                        deleted_at_ms: now_ms,
                        log: host.head(),
                        signature: signature.value,
                    })
            });
        }
        _ => {}
    }
    command
}

/// The number of the next version of a message.
fn after(message: &Message) -> u64 {
    let signed = message.signed.as_ref();
    signed.map_or(0, |signed| signed.signature.version.revision) + 1
}

struct App<'a> {
    host: &'a MemoryHost,
    key: &'a str,
}

impl App<'_> {
    fn message(&self, conversation: &ResourceId, seq: u64) -> Option<Message> {
        HostFacts::message(self.host, conversation, seq)
    }

    /// The name of the message that started the thread `seq` is in.
    fn root(&self, conversation: &ResourceId, seq: u64) -> Option<MessageName> {
        let named = self.message(conversation, seq)?;
        let root = match named.thread_root {
            None => named,
            Some(root) => self.message(conversation, root)?,
        };
        MessageName::of(&root)
    }

    fn changes(
        &self,
        message: &Message,
        says: Option<Content<'_>>,
        version: Version,
    ) -> Option<MessageSignature> {
        let root = message.thread_root;
        let root = root.and_then(|root| self.root(&message.conversation, root));
        let name = MessageName::of(message)?;
        self.signs(&message.conversation, &name, root, says, version)
    }

    fn signs(
        &self,
        conversation: &ResourceId,
        name: &MessageName,
        root: Option<MessageName>,
        says: Option<Content<'_>>,
        version: Version,
    ) -> Option<MessageSignature> {
        let found: Conversation = HostFacts::conversation(self.host, conversation)?;
        let written = Written {
            name,
            place: Place::of(&found)?,
            head: self.host.head(),
            thread_root: root.as_ref(),
            content: says,
        };
        let mut keys = TestKeys::default();
        let key = keys.make(self.key);
        written
            .sign(self.host.organization(), version, &keys, &key)
            .ok()
    }
}
