// An owner's removal of a member, and a person's own leave: entries of the
// membership log this device signs at the system's prompt (team contract
// D0, 4.3), judged on the log read to the host's end just before, with the
// sealed record's name. The host judges them again on its own log.

use dure_team::host::feature::JOIN;
use dure_team::host::Reply;
use dure_team::id::{ClientId, PrincipalId};

use super::client::{Answered, ClientError, DeviceClient, Failed};
use super::management::Management;
use super::membership::Reading;
use super::record::Kept;

impl DeviceClient {
    /// The log read to the host's end, or why nothing is judged on it.
    fn read_through_now(&self, kept: &Kept) -> Result<(), Failed> {
        match self.follow(kept)? {
            Reading::Read { .. } => Ok(()),
            Reading::Removed => Err(ClientError::Removed.into()),
            Reading::Broken { .. } | Reading::Conflict { .. } => {
                Err(ClientError::Unsignable.into())
            }
        }
    }

    /// Removes `principal` from the organization, as an owner, once the person
    /// confirmed it at the system's prompt; as of `at_ms`.
    pub fn remove_member(
        &self,
        kept: &Kept,
        principal: PrincipalId,
        at_ms: u64,
        client_id: &ClientId,
    ) -> Result<Answered<Reply>, Failed> {
        self.read_through_now(kept)?;
        let attested = self.with_sealed_state(kept, |state| {
            self.approve(
                kept,
                state,
                Management::Remove { principal, at_ms },
                &[JOIN],
                client_id,
            )
        })??;
        self.send_attested(kept, &attested)
    }

    /// Leaves the organization, once the person confirmed it at the system's
    /// prompt; as of `at_ms`. Once the host took it, the organization is gone
    /// for this device: its record, its keys and what this app held of it.
    /// Should that fail, the next reading of the log finds the person gone
    /// and drops what is left.
    pub fn leave(
        &self,
        kept: &Kept,
        at_ms: u64,
        client_id: &ClientId,
    ) -> Result<Answered<Reply>, Failed> {
        self.read_through_now(kept)?;
        let attested = self.with_sealed_state(kept, |state| {
            self.approve(kept, state, Management::Leave { at_ms }, &[JOIN], client_id)
        })??;
        let replied = self.send_attested(kept, &attested)?;
        let _ = self.gone(kept);
        Ok(replied)
    }
}

#[cfg(test)]
#[path = "membership_changes_tests.rs"]
mod tests;
