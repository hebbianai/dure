//! Files: keeping one that was received, attaching it to a message, and
//! fetching it through that message.
//!
//! - A file is the uploader's until a message of theirs carries it.
//! - A file is fetched only through a message that carries it, by whoever
//!   may read files in that conversation.
//! - Nothing is found by its hash: an upload always brings its bytes, and
//!   is never answered with "already here" for someone else's file.

use super::asked::Asked;
use super::decide::Draft;
use super::post::Posting;
use super::{Caller, Change, Disk, Host, Refusal, Reply};
use crate::admission::{MEMBER_STORAGE, kibibytes};
use crate::file::{Attachment, MAX_ATTACHMENTS, Received, Upload, check_file};
use crate::id::{AttachmentId, ClientId, ResourceId};
use crate::names::action;
use crate::policy::Actor;
use crate::resource::ResourceRef;

impl Draft<'_> {
    /// Keeps a file the adapter received for a conversation, for its
    /// uploader to attach to a message there.
    pub(super) fn upload(
        &mut self,
        asked: &Asked,
        conversation: &ResourceId,
        name: &str,
        received: &Received,
        client_id: &ClientId,
    ) -> Result<Reply, Refusal> {
        let actor = &asked.actor;
        self.conversation_for(actor, action::FILE_UPLOAD, conversation)?;

        // Sending the same file twice keeps it once. This is the uploader's
        // own file under the uploader's own name for the request: nothing
        // is said here about anyone else's.
        let sent = self
            .host
            .facts
            .upload_by_client(&actor.principal, client_id);
        if let Some(sent) = sent {
            let same = &sent.conversation == conversation
                && sent.file.bytes == received.bytes
                && sent.file.sha256 == received.sha256;
            return if same {
                Ok(Reply::Uploaded {
                    attachment: sent.file.id,
                })
            } else {
                Err(Refusal::ClientIdReused)
            };
        }
        check_file(name, received).map_err(|why| Refusal::InvalidFile(why.into()))?;
        if self.holds_secret(actor, name) {
            return Err(Refusal::InvalidFile("secret".into()));
        }
        if self.host.facts.disk() != Disk::Enough {
            return Err(Refusal::DiskLow);
        }

        // An agent's files count against the person it belongs to.
        let member = self
            .host
            .owner_of(&actor.principal)
            .unwrap_or_else(|| actor.principal.clone());
        let gate = self.storage_gate(&MEMBER_STORAGE, &member);
        let admission = self.admission(&gate, kibibytes(received.bytes));
        if !admission.is_accepted() {
            return Err(Refusal::Limited {
                limit: gate.key.limit,
                digest: false,
                until_ms: admission.until_ms(),
            });
        }

        let id = self.ids.attachment();
        self.changes.push(Change::PutUpload(Upload {
            file: Attachment {
                id: id.clone(),
                name: name.to_string(),
                media_type: received.media_type.clone(),
                bytes: received.bytes,
                sha256: received.sha256.clone(),
            },
            conversation: conversation.clone(),
            uploader: actor.principal.clone(),
            member,
            client_id: client_id.clone(),
            created_at_ms: self.context.now_ms,
            attached_to: None,
        }));
        Ok(Reply::Uploaded { attachment: id })
    }

    /// The files a message is to carry: each one the author's own, received
    /// for this conversation and carried by no message yet. Whoever may no
    /// longer add files here attaches none.
    pub(super) fn attached(
        &self,
        actor: &Actor,
        posting: &Posting<'_>,
        place: &ResourceRef,
    ) -> Result<Vec<Attachment>, Refusal> {
        let mut named: Vec<&AttachmentId> = Vec::new();
        for id in posting.attachments {
            if named.contains(&id) {
                continue;
            }
            // Measured as it grows, so a list of any length costs no more
            // to refuse than one that is one too long.
            if named.len() == MAX_ATTACHMENTS {
                return Err(Refusal::TooManyAttachments);
            }
            named.push(id);
        }
        if named.is_empty() {
            return Ok(Vec::new());
        }
        self.allow(actor, action::FILE_UPLOAD, place)?;
        named
            .into_iter()
            .map(|id| {
                self.host
                    .facts
                    .upload(posting.conversation, id)
                    .filter(|upload| {
                        upload.uploader == actor.principal && upload.attached_to.is_none()
                    })
                    .map(|upload| upload.file)
                    .ok_or(Refusal::UnknownAttachment)
            })
            .collect()
    }
}

/// One file of one message, for whoever may read files in its
/// conversation. Asked before the message is looked for: whoever may not
/// learns nothing of what is there.
pub(super) fn fetch(
    host: &Host<'_>,
    actor: &Actor,
    caller: &Caller,
    conversation: &ResourceId,
    seq: u64,
    attachment: &AttachmentId,
) -> Result<Attachment, Refusal> {
    host.allow(
        actor,
        action::of(action::FILE_READ),
        &host.conversation_ref(conversation),
        &caller.context,
    )?;
    host.facts
        .message(conversation, seq)
        .and_then(|message| {
            message
                .attachments
                .into_iter()
                .find(|file| &file.id == attachment)
        })
        .ok_or(Refusal::UnknownAttachment)
}
