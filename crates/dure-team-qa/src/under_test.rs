//! What a scenario needs from the host it checks.

use crate::clocks::Clocks;
use crate::credential::Credential;
use dure_hub_client::HubAddress;
use std::sync::Arc;

/// A device the host has taken in, and the credential it proves itself with.
#[derive(Clone)]
pub struct Member {
    pub credential: Arc<dyn Credential>,
}

impl Member {
    #[must_use]
    pub fn device_id(&self) -> &str {
        self.credential.device_id()
    }
}

/// A host of one team organization, as a scenario drives it.
///
/// The fake host ([`crate::fake::FakeHost`]) implements it from the
/// contract's text. The control plane's `tests/team_host.rs` implements it for
/// the real backend, with a member's real keys, joined through the real flow,
/// and its owner's operations.
pub trait HostUnderTest: Send + Sync {
    /// Where devices reach the host's team traffic: its relay id for teams
    /// and the certificate a member pins (contract 9.1).
    fn team_address(&self) -> &HubAddress;

    /// Where paired phones reach the same host. It shares the certificate,
    /// and a team credential gets nothing there.
    fn phone_address(&self) -> &HubAddress;

    /// The organization the host serves.
    fn organization_id(&self) -> &str;

    /// The clocks the host keeps.
    fn clocks(&self) -> Clocks;

    /// The device of the organization's owner.
    fn owner(&self) -> Member;

    /// A new member's device, joined and confirmed.
    fn admit(&self) -> Member;

    /// Remove `member`'s person from the organization, as an owner does.
    fn remove(&self, member: &Member);

    /// Replace the host by a build that predates team organizations: its
    /// phone id stays, and nothing registers its team id any more.
    fn downgrade(&self);
}
