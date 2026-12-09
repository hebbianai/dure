// An owner's take-down of a message in a channel: the message as this app
// checks it now, the one the window shows; its author from the sealed log;
// the rules from the log read to the host's end just before; the person's
// confirmation at the system's prompt; and only then the command.

use dure_team::host::feature::MODERATION;
use dure_team::host::Reply;
use dure_team::id::{ClientId, ResourceId};

use super::client::{Answered, ClientError, DeviceClient, Failed};
use super::management::{Management, ModeratedMessage};
use super::membership::Reading;
use super::messages::{Shown, Target};
use super::reading::{heard, told_too};
use super::record::Kept;

impl DeviceClient {
    /// Takes message `seq` of channel `conversation` down, a reply under
    /// `thread`'s root, once the person confirmed it at the system's prompt.
    ///
    /// It is the message the window shows, by `target`, as this app checks
    /// it now; a direct conversation's, one that is gone, or one this app
    /// cannot check is not taken down (`Unsignable`). Only an owner may, by
    /// the log read just before; the host judges it again on its own.
    pub fn take_down(
        &self,
        kept: &Kept,
        conversation: &ResourceId,
        seq: u64,
        thread: Option<u64>,
        target: &Target,
        client_id: &ClientId,
    ) -> Result<Answered<Reply>, Failed> {
        let unsignable = || Failed::from(ClientError::Unsignable);
        match self.follow(kept)? {
            Reading::Read { .. } => {}
            Reading::Removed => return Err(ClientError::Removed.into()),
            // A log that stops short, or another one, judges nothing.
            Reading::Broken { .. } | Reading::Conflict { .. } => return Err(unsignable()),
        }
        let mut place = self.conversation(kept, conversation)?;
        if self.place_is_held_otherwise(kept, &place)? {
            return Err(unsignable());
        }
        // A channel the host lists by no name it can keep is named by its
        // id: no name keeps an owner from taking its messages down.
        if place.name.is_none() {
            place.name = Some(place.id.as_str().to_owned());
        }
        let mut said = None;
        let told = |failed: Failed, said: Option<_>| match said {
            Some(said) => told_too(failed, said),
            None => failed,
        };
        let root = match thread {
            Some(root) => {
                let (root, fetched) = self.root(kept, &place, root)?;
                said = heard(said, fetched);
                Some(root.ok_or_else(|| told(unsignable(), said))?)
            }
            None => None,
        };
        let shown = self
            .shown_at(kept, &place, root.as_ref(), seq)
            .map_err(|failed| told(failed, said))?;
        let said = heard(said, Some(shown.key_use));
        let (Shown::Signed { message, .. } | Shown::Agent { message }) = &shown.document;
        if !target.names(message) {
            return Err(told(unsignable(), said));
        }
        let moderated = ModeratedMessage::of(&place, &shown.document)
            .ok_or_else(|| told(unsignable(), said))?;
        let attested = self
            .with_sealed_state(kept, |state| {
                self.approve(
                    kept,
                    state,
                    Management::TakeDown { message: moderated },
                    &[MODERATION],
                    client_id,
                )
            })
            .map_err(|failed| told(failed, said))?
            .map_err(|error| told(error.into(), said))?;
        self.send_attested(kept, &attested)
            .map_err(|failed| told(failed, said))
    }
}

#[cfg(test)]
#[path = "moderation_tests.rs"]
mod tests;
