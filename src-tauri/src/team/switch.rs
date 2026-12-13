//! Whether team chat is on for this computer (#1286): its backend keeps the
//! person's choice, and the app follows what it last said.
//!
//! Off, this app opens no connection to a workspace's host, whoever asks: a
//! window, a join that waits, a leave an earlier run did not finish. So the
//! check stands where the calls leave the app, and not at each command. A
//! call then reads as a host that was not reached, which every caller knows:
//! what was sent is kept, for its person to send again, and it is never taken
//! for a host's silence. What is kept here stays as it is.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use dure_hub_client::team::TeamHost;
use dure_hub_client::HubClientError;

use super::client::{Called, Calls, Signer, Watching};
use super::join::{Committing, JoinCalls};

/// On only once the backend said so: an app that has not heard yet reaches
/// nobody.
#[derive(Clone, Debug, Default)]
pub(super) struct Switch(Arc<AtomicBool>);

impl Switch {
    pub(super) fn is_on(&self) -> bool {
        self.0.load(Ordering::SeqCst)
    }

    /// Says whether that changed it.
    pub(super) fn turn(&self, on: bool) -> bool {
        self.0.swap(on, Ordering::SeqCst) != on
    }
}

/// The calls of `C`, made only while the switch is on.
pub(super) struct Switched<C> {
    calls: C,
    switch: Switch,
}

impl<C> Switched<C> {
    pub(super) fn new(calls: C, switch: Switch) -> Self {
        Self { calls, switch }
    }
}

fn off() -> HubClientError {
    HubClientError::Unreachable("team chat is off on this computer".into())
}

fn not_made<T>() -> Called<T> {
    Called {
        opened: None,
        ended: Err(off()),
    }
}

impl<C: Calls> Calls for Switched<C> {
    fn query(&self, host: &TeamHost, sign: Signer<'_>, query: &[u8]) -> Called {
        if !self.switch.is_on() {
            return not_made();
        }
        self.calls.query(host, sign, query)
    }

    fn command(
        &self,
        host: &TeamHost,
        client_id: &str,
        sign: Signer<'_>,
        command: &[u8],
        attestation: &[u8],
    ) -> Called {
        if !self.switch.is_on() {
            return not_made();
        }
        self.calls
            .command(host, client_id, sign, command, attestation)
    }

    fn watch(&self, host: &TeamHost, sign: Signer<'_>, watch: &[u8]) -> Called<Box<dyn Watching>> {
        if !self.switch.is_on() {
            return not_made();
        }
        self.calls.watch(host, sign, watch)
    }
}

impl<C: JoinCalls> JoinCalls for Switched<C> {
    fn open(
        &self,
        host: &TeamHost,
        sign: Signer<'_>,
    ) -> Result<Box<dyn Committing>, HubClientError> {
        if !self.switch.is_on() {
            return Err(off());
        }
        self.calls.open(host, sign)
    }
}

#[cfg(test)]
mod tests {
    use super::super::client::{ClientError, DeviceClient};
    use super::super::membership::Reading;
    use super::super::test_host::{opens, page, Organization, TestHost};
    use super::*;

    /// Off, and before the backend said anything, the host is not asked and
    /// the device's key signs nothing. Turned on, the same client goes on
    /// from where it was.
    #[test]
    fn nothing_reaches_a_host_while_team_chat_is_off() {
        let organization = Organization::new();
        let host = TestHost::new(
            &organization.member.organizations,
            [opens(1, page(&organization.log))],
        );
        let switch = Switch::default();
        let client = DeviceClient::with_calls(
            organization.member.organizations.clone(),
            Box::new(Switched::new(host.clone(), switch.clone())),
        );
        let kept = &organization.member.kept;
        let refused = || match client.follow(kept) {
            Err(failed) => matches!(
                failed.error,
                ClientError::Hub(HubClientError::Unreachable(_))
            ),
            Ok(_) => false,
        };
        assert!(refused());
        assert!(host.seen().is_empty(), "a host was asked while it was off");

        assert!(switch.turn(true));
        assert!(!switch.turn(true), "on already");
        assert_eq!(client.follow(kept), Ok(Reading::Read { head: 2 }));
        assert_eq!(host.seen().len(), 1);

        assert!(switch.turn(false));
        assert!(refused());
        assert!(host.seen().is_empty());
    }
}
