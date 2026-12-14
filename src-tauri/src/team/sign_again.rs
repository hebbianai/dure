//! Signing again the person's own changes that a host which went back lost
//! (PR 4 of #1402; D0 4.1 rule 4, as the lead ruled on it).
//!
//! Only at the person's press of the sheet's button, through the window,
//! never on its own and never from the CLI's control server. The batch comes
//! from a reading that reached the host's end, never from a window. One
//! prompt names every change it covers, at most [`MOST_RESTORED`], and each
//! approval signs that change alone. When the host's log moved meanwhile,
//! whatever approvals are left go unused: what is left is worked out again,
//! from a new reading, and asked about anew, once.

use dure_team::host::{Answer, Query, Refusal};
use dure_team::id::ClientId;
use dure_team::identity::{
    Again, Change, LogEntry, Logs, Member, Membership, MembershipLog, PersonRef, Reader, WentBack,
};

use super::client::{ClientError, DeviceClient, Failed};
use super::lock;
use super::management::{SealedState, ToRestore};
use super::presence::{restorable, MOST_RESTORED};
use super::record::Kept;
use super::went_back::{refusal, Devices};

/// The most entries kept beside the host's log that signing again reads:
/// the core's own bound for them.
const MAX_BESIDE: usize = dure_team::identity::MAX_BESIDE;

/// How many beside entries one question asks for.
const BESIDE_PAGE: usize = 50;

/// What signing again came to.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SignedAgain {
    /// Nothing of the person's own is left to sign again, after `signed`.
    Done { signed: usize },
    /// The host's log moved again while it was given them, or it answered
    /// and kept nothing: `signed` went, and the next reading tells what is
    /// left.
    Moved { signed: usize },
    /// Nothing could be signed when it was worked out, after `signed`: why.
    Unsigned { signed: usize, why: Unsigned },
}

/// Why nothing of the person's own could be signed again.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Unsigned {
    /// Not all the host keeps beside its log was read: a removal there
    /// could make a change wrong.
    Unread,
    /// The person is no owner on the host's log.
    NotAnOwner,
    /// Nothing of theirs is to be signed again.
    Nothing,
}

/// What a fresh comparison found to sign again.
enum Found {
    Batch(Box<Batch>),
    Not(Unsigned),
}

/// A batch to sign again, with the two readings it is signed on.
struct Batch {
    changes: Vec<ToRestore>,
    /// The host's log as this app reads it.
    followed: MembershipLog,
    /// The host's log as the host has it.
    host: MembershipLog,
}

/// How a prompt's batch went.
enum Sent {
    All,
    /// The host's log moved: the rest is worked out again.
    Moved,
}

impl DeviceClient {
    /// Signs again the person's own changes the host lost, as their press of
    /// the sheet's button asks, a prompt at a time. Nothing is signed that a
    /// prompt they confirmed did not name.
    ///
    /// Blocks while they are asked, so never call it on the main thread.
    pub fn sign_again(
        &self,
        kept: &Kept,
        fresh: &mut dyn FnMut() -> Result<ClientId, Failed>,
    ) -> Result<SignedAgain, Failed> {
        let mut signed = 0;
        let mut moved = false;
        // What the last round gave the host: the same again means it keeps
        // nothing it is given.
        let mut last: Option<Vec<Change>> = None;
        loop {
            self.read_through_now(kept)?;
            let Batch {
                mut changes,
                mut followed,
                mut host,
            } = match self.to_restore(kept)? {
                Found::Batch(batch) if !batch.changes.is_empty() => *batch,
                Found::Batch(_) | Found::Not(Unsigned::Nothing) if signed > 0 => {
                    return Ok(SignedAgain::Done { signed })
                }
                Found::Batch(_) => {
                    return Ok(SignedAgain::Unsigned {
                        signed,
                        why: Unsigned::Nothing,
                    })
                }
                Found::Not(why) => return Ok(SignedAgain::Unsigned { signed, why }),
            };
            changes.truncate(MOST_RESTORED);
            let these: Vec<Change> = changes.iter().map(|each| each.change.clone()).collect();
            if last.as_ref() == Some(&these) {
                return Ok(SignedAgain::Moved { signed });
            }
            let current = self.current_record(kept)?;
            let sealed = followed.clone();
            let state = SealedState {
                name: &current.joined().name,
                log: &sealed,
            };
            let sent = self.with_workspace(kept, state, |workspace| {
                let approvals = workspace.approve_restore(&changes)?;
                for (restoring, approved) in changes.iter().zip(approvals) {
                    let client_id = fresh()?;
                    let attested = workspace.sign_restored(
                        restoring,
                        &mut followed,
                        &mut host,
                        approved,
                        &client_id,
                    )?;
                    match self.send_attested(kept, &attested) {
                        Ok(_) => signed += 1,
                        Err(failed) => match refusal(&failed) {
                            Some(Refusal::LogOutOfOrder { .. } | Refusal::LogConflict(_)) => {
                                return Ok(Sent::Moved)
                            }
                            _ => return Err(failed),
                        },
                    }
                }
                Ok::<_, Failed>(Sent::All)
            })??;
            last = matches!(sent, Sent::All).then_some(these);
            if let Sent::Moved = sent {
                // Once more from a new reading, under a new prompt; a second
                // move ends it.
                if moved {
                    return Ok(SignedAgain::Moved { signed });
                }
                moved = true;
            }
        }
    }

    /// What the person may sign again now, by a comparison of their own
    /// history with the host's log and all the host keeps beside it; or why
    /// nothing: no history set aside, the host took no other one, not all
    /// beside its log was read, or they are no owner there.
    fn to_restore(&self, kept: &Kept) -> Result<Found, Failed> {
        let followed = self.followed(kept)?;
        let Some(inputs) = lock(&followed).restore_inputs() else {
            return Ok(Found::Not(Unsigned::Nothing));
        };
        let Some(beside) = self.host_beside(kept, inputs.head.seq)? else {
            return Ok(Found::Not(Unsigned::Unread));
        };
        let joined = kept.joined();
        let keys = self.organizations.keys(kept).map_err(ClientError::from)?;
        let me = PersonRef {
            principal: joined.principal.clone(),
            person_key: joined.person_key,
        };
        let devices = Devices::of(&joined.organization, &keys, &inputs.devices);
        let may_attest = |member: &Member| devices.attests(member);
        let reader = Reader {
            organization: &joined.organization,
            root_key: &joined.root_key,
            keys: &keys,
            me: &me,
            seen: &inputs.seen,
            may_attest: &may_attest,
        };
        let logs = Logs {
            ours: &inputs.own.entries,
            theirs: &inputs.theirs,
            beside: &beside,
        };
        let WentBack::Parted(parted) = reader.compare(logs) else {
            return Ok(Found::Not(Unsigned::Nothing));
        };
        let changes = match &parted.again {
            Again::Sign { changes, .. } => changes,
            Again::NotAnOwner { .. } => return Ok(Found::Not(Unsigned::NotAnOwner)),
            Again::Unread => return Ok(Found::Not(Unsigned::Unread)),
        };
        // Each named by whom it is about, as the host's log has them (the
        // window names them so too): one nobody can be named for, or an
        // admission to a role the prompt has no words for, is not signed.
        let changes = changes
            .iter()
            .filter_map(|change| {
                let member = match change {
                    Change::Member { member, .. } if !restorable(&member.role) => return None,
                    Change::Member { member, .. } => member.clone(),
                    Change::Removal { departed, .. } => {
                        parted.followed.person(&departed.principal)?.member
                    }
                    Change::Leave { .. } | Change::Unknown => return None,
                };
                let device = match change {
                    Change::Member { .. } => devices.of_member(&member).cloned(),
                    _ => None,
                };
                Some(ToRestore {
                    change: change.clone(),
                    member,
                    device,
                })
            })
            .collect();
        Ok(Found::Batch(Box::new(Batch {
            changes,
            followed: parted.followed.clone(),
            host: parted.host.clone(),
        })))
    }

    /// Everything the host keeps beside its log, after its newest entry
    /// `head`; none where that was not all of it: past the core's bound, or a
    /// page that brought nothing while the host said more follow. A removal
    /// in what was not read could make a change signed again wrong.
    fn host_beside(&self, kept: &Kept, head: u64) -> Result<Option<Vec<LogEntry>>, Failed> {
        let mut beside: Vec<LogEntry> = Vec::new();
        loop {
            let asked = Query::Members {
                after: head,
                superseded_after: beside.len() as u64,
                limit: BESIDE_PAGE,
            };
            let answer = self.query::<Answer>(kept, &["members.v1"], &asked)?;
            let Answer::Members(page) = answer.document else {
                return Err(Failed {
                    error: ClientError::Frame,
                    key_use: Some(answer.key_use),
                });
            };
            let before = beside.len();
            beside.extend(page.superseded.into_iter().map(|logged| logged.entry));
            if beside.len() > MAX_BESIDE {
                return Ok(None);
            }
            if !page.more {
                return Ok(Some(beside));
            }
            if beside.len() == before {
                return Ok(None);
            }
        }
    }
}

#[cfg(test)]
#[path = "sign_again_tests.rs"]
mod tests;
