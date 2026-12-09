//! A frozen organization (D0 6, and the lead's ruling on #1433 of
//! 2026-12-09).
//!
//! Its host freezes it by itself, mostly in answer to an incident. That only
//! takes away, so it asks nobody and nothing is signed. From then on the
//! organization is read-only:
//! - every query is answered, the watch included, and `hello` says it is
//!   frozen;
//! - every command is refused `frozen`, but for those that let its owners act
//!   on the incident without opening it again, anyone leave (nobody is ever
//!   trapped in a workspace), and any member's app give the host back the
//!   membership entries owners signed, so a host restored from an older copy
//!   gets back a removal it lost;
//! - joins are refused too.
//!
//! Only an owner, present at their device, opens it again.

use super::decide::Draft;
use super::{Change, Command, Host, Refusal, Reply};
use crate::names::action;
use crate::policy::Actor;

/// What its host writes to freeze the organization: nothing when it is
/// frozen already.
pub fn freeze(host: &Host<'_>) -> Vec<Change> {
    if host.facts.frozen() {
        Vec::new()
    } else {
        vec![Change::Freeze]
    }
}

/// Whether `command` is still carried out in a frozen organization, each
/// under its own policy as ever: opening it again, taking a member out,
/// taking a message down, leaving, and giving the host back entries of its
/// membership log, or keeping them beside it. Those are nobody's new act,
/// only what owners signed. Every other command is refused, and so is one
/// added later until it is named here.
pub fn goes_on_frozen(command: &Command) -> bool {
    matches!(
        command,
        Command::Unfreeze
            | Command::RemoveMember { .. }
            | Command::LeaveOrganization { .. }
            | Command::Moderate { .. }
            | Command::ExtendLog { .. }
            | Command::KeepSuperseded { .. }
    )
}

impl Host<'_> {
    /// Refuses what a frozen organization does not take: a command that does
    /// not go on there, and anything of a join. Asked once where the caller
    /// stands is settled, so that someone who is gone is told that first.
    pub(super) fn unfrozen(&self) -> Result<(), Refusal> {
        if self.facts.frozen() {
            return Err(Refusal::Frozen);
        }
        Ok(())
    }
}

impl Draft<'_> {
    /// Opens the organization again, as an owner present at their device.
    /// One that is not frozen stays as it is.
    pub(super) fn unfreeze(&mut self, actor: &Actor) -> Result<Reply, Refusal> {
        let organization = self.host.organization_ref();
        self.allow(actor, action::ORGANIZATION_MANAGE, &organization)?;
        if self.host.facts.frozen() {
            self.changes.push(Change::Unfreeze);
        }
        Ok(Reply::Done)
    }
}
