// An owner's removal of a member, and a person's own leave: entries of the
// membership log this device signs at the system's prompt (team contract
// D0, 4.3), judged on the log read to the host's end just before, with the
// sealed record's name. The host judges them again on its own log.
//
// A leave the host took always ends with the organization gone here. Its
// signed bytes are noted before they go, sent again as they went until the
// host answers, and noted as left before anything is dropped: a lost reply
// or a stop at any point leaves the note to finish it (`settle_leaves`).

use dure_team::host::feature::JOIN;
use dure_team::host::Reply;
use dure_team::id::{ClientId, PrincipalId};
use dure_team::identity::Attestation;
use serde::{Deserialize, Serialize};

use super::client::{Answered, ClientError, DeviceClient, Failed};
use super::command::Attested;
use super::management::Management;
use super::membership::Reading;
use super::pending::{bearing, Refused};
use super::record::{Kept, Note};

/// A leave this device signed, as its note keeps it.
#[derive(Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "leave", rename_all = "snake_case", deny_unknown_fields)]
enum Leaving {
    /// Signed and not answered yet: sent again as it went.
    #[serde(rename_all = "camelCase")]
    Signed {
        client_id: ClientId,
        frame: Vec<u8>,
        attestation: Attestation,
    },
    /// The host took it: what is left here goes.
    Left,
}

impl Leaving {
    fn of(attested: &Attested) -> Self {
        Self::Signed {
            client_id: attested.client_id.clone(),
            frame: attested.frame.clone(),
            attestation: attested.attestation.clone(),
        }
    }
}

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
    /// prompt; as of `at_ms`. A leave this device signed before and the host
    /// did not answer goes again as it went, and nobody is asked twice. Once
    /// the host took it, the organization is gone for this device: its
    /// record, its keys and what this app held of it.
    ///
    /// Not answered, or refused for now (busy, frozen), it stays noted and is
    /// sent again. Judged and refused, it goes. Refused because this device
    /// is out already, a reading says whether by this leave.
    pub fn leave(&self, kept: &Kept, at_ms: u64, client_id: &ClientId) -> Result<(), Failed> {
        let attested = match self.leaving(kept) {
            Some(Leaving::Left) => return self.left(kept),
            Some(Leaving::Signed {
                client_id,
                frame,
                attestation,
            }) => Attested {
                client_id,
                frame,
                attestation,
            },
            None => {
                self.read_through_now(kept)?;
                let attested = self.with_sealed_state(kept, |state| {
                    self.approve(kept, state, Management::Leave { at_ms }, &[JOIN], client_id)
                })??;
                // Noted before it goes, so that a lost reply or a stop sends
                // the same bytes again.
                self.note_leaving(kept, &Leaving::of(&attested))?;
                attested
            }
        };
        self.send_leave(kept, &attested)
    }

    /// Sends a noted leave, and settles its note by the host's answer.
    fn send_leave(&self, kept: &Kept, attested: &Attested) -> Result<(), Failed> {
        let failed = match self.send_attested(kept, attested) {
            Ok(_) => return self.left(kept),
            Err(failed) => failed,
        };
        match &failed.error {
            ClientError::Refused(document) => match bearing(document) {
                Refused::Judged => {
                    let _ = self.organizations.unnote(Note::Leaving, kept.id());
                    Err(failed)
                }
                // Out already: by this leave, its reply lost, or by an owner.
                // A reading tells, and ends it here either way.
                Refused::Revoked => match self.follow(kept) {
                    Ok(Reading::Removed) => {
                        let _ = self.organizations.unnote(Note::Leaving, kept.id());
                        Ok(())
                    }
                    _ => Err(failed),
                },
                Refused::Unjudged => Err(not_sent(failed)),
            },
            _ => Err(not_sent(failed)),
        }
    }

    /// The host took the leave: noted as left, then the organization goes
    /// here, and the note with it. A stop in between leaves the note.
    fn left(&self, kept: &Kept) -> Result<(), Failed> {
        self.note_leaving(kept, &Leaving::Left)?;
        self.gone(kept)?;
        let _ = self.organizations.unnote(Note::Leaving, kept.id());
        Ok(())
    }

    fn leaving(&self, kept: &Kept) -> Option<Leaving> {
        let notes = self.organizations.notes(Note::Leaving);
        let (_, body) = notes.into_iter().find(|(id, _)| id == kept.id())?;
        serde_json::from_slice(&body).ok()
    }

    fn note_leaving(&self, kept: &Kept, leaving: &Leaving) -> Result<(), Failed> {
        let body = serde_json::to_vec(leaving).map_err(|_| ClientError::Unsignable)?;
        self.organizations
            .note(Note::Leaving, kept.id(), &body)
            .map_err(|error| ClientError::from(error).into())
    }

    /// Finishes the leaves a stop or a lost reply left noted: one the host
    /// took goes here; one it has not answered is sent again as it went. A
    /// note whose record is gone goes with it. Blocks on the host.
    pub fn settle_leaves(&self) {
        let records: Vec<Kept> = self
            .organizations
            .list()
            .unwrap_or_default()
            .into_iter()
            .filter_map(Result::ok)
            .collect();
        for (id, _) in self.organizations.notes(Note::Leaving) {
            match records.iter().find(|kept| kept.id() == id) {
                Some(kept) => {
                    if let Some(leaving) = self.leaving(kept) {
                        let _ = match leaving {
                            Leaving::Left => self.left(kept),
                            Leaving::Signed {
                                client_id,
                                frame,
                                attestation,
                            } => self.send_leave(
                                kept,
                                &Attested {
                                    client_id,
                                    frame,
                                    attestation,
                                },
                            ),
                        };
                    }
                }
                // Gone, and not only unreadable now: the note goes too.
                None if !self.organizations.has_record(&id) => {
                    let _ = self.organizations.unnote(Note::Leaving, &id);
                }
                None => {}
            }
        }
    }
}

/// A leave the host did not answer, or refused for now: kept, and sent
/// again.
fn not_sent(failed: Failed) -> Failed {
    Failed {
        error: ClientError::NotSent(Box::new(failed.error)),
        key_use: failed.key_use,
    }
}

#[cfg(test)]
#[path = "membership_changes_tests.rs"]
mod tests;
