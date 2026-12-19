//! Tells each computer which full Hosts this phone reaches by itself (#2247):
//! it is paired with the hub each of them runs, and takes its alerts there.
//! The computer lists the agents on those Hosts too, and leaves out an alert
//! the Host says this phone already has (`dure_hub_protocol::held_hosts`).
//!
//! # When it is sent
//!
//! With every push sync, after the registrations ([`tell_all`]): as the app
//! comes to the front, and once the phone paired with or forgot a hub. The
//! list is whole each time. It names a Host from the sync that registered this
//! phone's alerts there until the phone forgets it or stops its alerts. A sync
//! that only could not reach the Host takes it off no list.
//!
//! A computer that may have a list naming a Host ([`HubEntry::told_hosts`])
//! gets the empty one too, until it says it has it. Any other is not asked for
//! nothing.
//!
//! # What it costs when it does not arrive
//!
//! An alert that comes twice until the next sync, never one left out: the
//! computer asks the Host about each. So it is also the next sync that names a
//! Host on a box the computer only named since, in a catalog read after this
//! one.

use crate::hub_client::{self, HubClientError};
use crate::hub_store::{self, HubEntry};
use crate::push::{HubPushOutcome, SyncCode};
use dure_hub_protocol::held_hosts::{self, HeldHost};
use dure_hub_protocol::hello::HubRequest;
use std::io::{Read, Write};
use std::path::Path;

/// Tells every computer in the list at `store` that takes it which of its
/// boxes this phone holds. `alerts` is whether the sync that ended with
/// `outcomes` registered alerts, not stopped them. `guard` refuses to write
/// once the device was reset, and `dial` opens one fresh connection to a
/// computer.
pub(crate) fn tell_all<S: Read + Write, G, E>(
    store: &Path,
    guard: impl Fn() -> Result<G, E>,
    alerts: bool,
    outcomes: &[HubPushOutcome],
    mut dial: impl FnMut(&HubEntry) -> Result<S, HubClientError>,
) {
    // Read after the registrations: a hub forgotten meanwhile is held no more.
    let Ok(document) = hub_store::load(store) else {
        return;
    };
    let reached = |hub: &HubEntry| {
        let outcome = outcomes.iter().find(|outcome| outcome.id == hub.id)?;
        match (&outcome.error, outcome.code) {
            (None, _) => Some(Reached::Yes),
            (_, Some(SyncCode::ComputerUnreachable)) => Some(Reached::Away),
            _ => None,
        }
    };
    let hosts: Vec<(&HubEntry, Reached)> = document
        .hubs
        .iter()
        .filter(|hub| alerts && hub.account.is_some())
        .filter_map(|hub| Some((hub, reached(hub)?)))
        .collect();
    for computer in document.hubs.iter().filter(|hub| hub.held_hosts) {
        let held = held_on(computer, &hosts);
        let news = !held.is_empty() || !computer.told_hosts.is_empty();
        // One the sync just failed to reach would only be waited for again.
        if !news || reached(computer) == Some(Reached::Away) {
            continue;
        }
        let keep = || {
            hub_store::change(store, &guard, |document| {
                hub_store::note_told(document, &computer.id, &held)
            })
        };
        // A list that names a Host is kept before it is sent, as its answer may
        // be lost; one that could not be kept is not sent, as nothing would
        // take it back.
        if !held.is_empty() && !keep() {
            continue;
        }
        match tell(computer, held.clone(), &mut dial) {
            Ok(true) => {
                keep();
            }
            Ok(false) => {}
            Err(detail) => eprintln!("A computer was not told of this phone's Hosts: {detail}"),
        }
    }
}

/// How a hub met the last push sync, when it did not refuse it.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reached {
    Yes,
    Away,
}

/// The boxes of `computer` on the account of one of `hosts`, and who this phone
/// is there. A Host that was away is named only where it was before.
fn held_on(computer: &HubEntry, hosts: &[(&HubEntry, Reached)]) -> Vec<HeldHost> {
    computer
        .boxes
        .iter()
        .filter_map(|on| {
            hosts.iter().find_map(|(hub, reached)| {
                let named = HeldHost {
                    box_id: on.box_id.clone(),
                    device_id: hub.device_id.clone()?,
                };
                let holds = hub.account.as_ref()?.is_account_of(&on.account)
                    && (*reached == Reached::Yes || computer.told_hosts.contains(&named));
                holds.then_some(named)
            })
        })
        .collect()
}

/// Whether the computer keeps `hosts` from now on.
fn tell<S: Read + Write>(
    computer: &HubEntry,
    hosts: Vec<HeldHost>,
    dial: &mut impl FnMut(&HubEntry) -> Result<S, HubClientError>,
) -> Result<bool, String> {
    let mut stream = dial(computer).map_err(|error| error.to_string())?;
    let request = HubRequest::HeldHostsV1 { hosts };
    hub_client::handshake_for(&mut stream, &computer.token, request)
        .map_err(|error| error.to_string())?;
    held_hosts::read(&mut stream)
        .map(|result| result.saved)
        .map_err(|error| error.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_desk::{ack, Desk};
    use dure_hub_protocol::catalog::HubBox;
    use dure_hub_protocol::held_hosts::HubHeldHostsResult;
    use dure_hub_protocol::offer::HostMachine;

    const LAPTOP: &str = "SHA256:laptop";
    const HOST: &str = "SHA256:host";

    fn account(user: &str, keys: &[char]) -> HostMachine {
        let key = |of: &char| format!("SHA256:{}", of.to_string().repeat(43));
        HostMachine {
            user: user.into(),
            host_key_fingerprints: keys.iter().map(key).collect(),
        }
    }

    fn hub(id: &str) -> HubEntry {
        HubEntry {
            id: id.into(),
            box_label: "Studio".into(),
            endpoint: "192.168.0.12:47823".into(),
            fingerprint: id.into(),
            token: "paired-token".into(),
            relay_endpoint: None,
            server_id: None,
            push_registration: None,
            account: None,
            device_id: None,
            boxes: Vec::new(),
            held_hosts: false,
            told_hosts: Vec::new(),
        }
    }

    /// A computer that takes the list and reaches `boxes`.
    fn laptop(boxes: &[(&str, HostMachine)]) -> HubEntry {
        let boxes = boxes.iter().map(|(box_id, account)| HubBox {
            box_id: (*box_id).into(),
            account: account.clone(),
        });
        HubEntry {
            boxes: boxes.collect(),
            held_hosts: true,
            ..hub(LAPTOP)
        }
    }

    /// One that reaches the Host of [`host`].
    fn on_host() -> HubEntry {
        laptop(&[("ssh:build", account("dev", &['A']))])
    }

    /// A Host's own hub, which knows this phone as `device-host`.
    fn host() -> HubEntry {
        HubEntry {
            account: Some(account("dev", &['A', 'B'])),
            device_id: Some("device-host".into()),
            ..hub(HOST)
        }
    }

    fn registered(id: &str) -> HubPushOutcome {
        HubPushOutcome {
            id: id.into(),
            computer: "Studio".into(),
            error: None,
            code: None,
        }
    }

    fn failed(id: &str, code: SyncCode) -> HubPushOutcome {
        HubPushOutcome {
            error: Some("failed".into()),
            code: Some(code),
            ..registered(id)
        }
    }

    fn both() -> [HubPushOutcome; 2] {
        [registered(LAPTOP), registered(HOST)]
    }

    fn answer(saved: bool) -> Vec<u8> {
        let mut reply = ack();
        reply.extend(held_hosts::encode(&HubHeldHostsResult::of(saved)).unwrap());
        reply
    }

    fn named(hosts: &[(&str, &str)]) -> Vec<HeldHost> {
        let host = |(box_id, device_id): &(&str, &str)| HeldHost {
            box_id: (*box_id).into(),
            device_id: (*device_id).into(),
        };
        hosts.iter().map(host).collect()
    }

    fn build() -> Vec<HeldHost> {
        named(&[("ssh:build", "device-host")])
    }

    /// A phone with its real list of computers on disk.
    struct Phone(tempfile::TempDir);

    impl Phone {
        fn with(hubs: &[HubEntry]) -> Self {
            let phone = Self(tempfile::tempdir().unwrap());
            phone.edit(|saved| saved.extend_from_slice(hubs));
            phone
        }
        fn store(&self) -> std::path::PathBuf {
            self.0.path().join(hub_store::HUB_STORE_FILE)
        }
        fn edit(&self, change: impl FnOnce(&mut Vec<HubEntry>)) {
            let mut document = hub_store::load(&self.store()).unwrap();
            change(&mut document.hubs);
            hub_store::save(&self.store(), &document).unwrap();
        }
        /// The lists one sync sends, to computers that answer with `replies`.
        fn sync(
            &self,
            alerts: bool,
            outcomes: &[HubPushOutcome],
            replies: Vec<Vec<u8>>,
        ) -> Vec<Vec<HeldHost>> {
            let mut desk = Desk::answering(replies);
            let guard = || Ok::<_, ()>(());
            tell_all(&self.store(), guard, alerts, outcomes, |_| desk.dial());
            let sent = desk.requests().into_iter().map(|request| match request {
                HubRequest::HeldHostsV1 { hosts } => hosts,
                other => panic!("{other:?}"),
            });
            sent.collect()
        }
        /// The list the laptop may have, as this phone keeps it.
        fn told(&self) -> Vec<HeldHost> {
            let hubs = hub_store::load(&self.store()).unwrap().hubs;
            let laptop = hubs.into_iter().find(|hub| hub.id == LAPTOP);
            laptop.unwrap().told_hosts
        }
    }

    #[test]
    fn a_computer_hears_its_boxes_on_a_held_account_and_no_other() {
        let boxes = [
            ("ssh:build", account("dev", &['B', 'C'])),
            ("ssh:alias", account("dev", &['A'])),
            ("ssh:root", account("root", &['A'])),
            ("ssh:gate", account("dev", &['C'])),
        ];
        let phone = Phone::with(&[laptop(&boxes), host()]);
        let held = named(&[("ssh:build", "device-host"), ("ssh:alias", "device-host")]);
        let sent = phone.sync(true, &both(), vec![answer(true)]);
        assert_eq!((sent, phone.told()), (vec![held.clone()], held));
    }

    /// The Host is named once its own hub alerts this phone, as who this phone
    /// is there.
    #[test]
    fn a_host_that_does_not_alert_this_phone_is_not_named() {
        let unknown = HubEntry {
            device_id: None,
            ..host()
        };
        let with = |of_host| [registered(LAPTOP), of_host];
        for (host, outcomes, alerts) in [
            (
                host(),
                &with(failed(HOST, SyncCode::SetupPending))[..],
                true,
            ),
            (
                host(),
                &with(failed(HOST, SyncCode::ComputerUnreachable)),
                true,
            ),
            (host(), &[registered(LAPTOP)], true),
            (host(), &both(), false),
            (unknown, &both(), true),
        ] {
            let phone = Phone::with(&[on_host(), host]);
            let sent = phone.sync(alerts, outcomes, vec![answer(true)]);
            assert_eq!((sent, phone.told()), (vec![], vec![]));
        }
    }

    /// A Host the sync could not reach still has this phone's registration, so
    /// the computer keeps it. One that refused it has not.
    #[test]
    fn a_host_that_is_only_away_stays_named() {
        let phone = Phone::with(&[on_host(), host()]);
        let synced = |of_host| phone.sync(true, &[registered(LAPTOP), of_host], vec![answer(true)]);
        assert_eq!(synced(registered(HOST)), [build()]);
        let away = failed(HOST, SyncCode::ComputerUnreachable);
        assert_eq!(synced(away), [build()]);
        assert_eq!(phone.told(), build());
        assert_eq!(synced(failed(HOST, SyncCode::SetupPending)), [vec![]]);
        assert_eq!(phone.told(), []);
    }

    /// A computer that predates the list or went back to such a build, or that
    /// reaches none of the Hosts, is not asked: it would cost each sync a
    /// connection.
    #[test]
    fn a_computer_with_nothing_to_hear_is_not_asked() {
        let before = HubEntry {
            held_hosts: false,
            ..on_host()
        };
        let went_back = HubEntry {
            told_hosts: build(),
            ..before.clone()
        };
        let elsewhere = laptop(&[("ssh:gate", account("dev", &['C']))]);
        for computer in [before, went_back, laptop(&[]), elsewhere] {
            let phone = Phone::with(&[computer, host()]);
            let sent = phone.sync(true, &both(), vec![answer(true)]);
            assert_eq!(sent, Vec::<Vec<HeldHost>>::new());
        }
    }

    /// Once the phone left the last Host, the computer hears so, again on each
    /// sync until it says it has it, and then no more.
    #[test]
    fn the_last_host_left_is_told_until_the_computer_has_it() {
        let phone = Phone::with(&[on_host(), host()]);
        assert_eq!(phone.sync(true, &both(), vec![answer(true)]), [build()]);

        phone.edit(|hubs| hubs.retain(|hub| hub.id != HOST));
        let left = |replies| phone.sync(true, &[registered(LAPTOP)], replies);
        for lost in [answer(false), ack()] {
            assert_eq!(left(vec![lost]), [vec![]]);
            assert_eq!(phone.told(), build());
        }
        assert_eq!(left(vec![answer(true)]), [vec![]]);
        assert_eq!(left(vec![answer(true)]), Vec::<Vec<HeldHost>>::new());
    }

    /// With alerts off no Host sends this phone any, so it holds none.
    #[test]
    fn alerts_off_takes_the_hosts_back() {
        let phone = Phone::with(&[on_host(), host()]);
        assert_eq!(phone.sync(true, &both(), vec![answer(true)]), [build()]);
        assert_eq!(phone.sync(false, &both(), vec![answer(true)]), [vec![]]);
        assert_eq!(phone.told(), []);
    }

    /// The computer may have kept a list whose answer was lost: it counts as
    /// told. What this phone could not note would never be taken back, so it is
    /// not sent.
    #[test]
    fn a_list_is_noted_before_it_is_sent_or_not_sent() {
        let phone = Phone::with(&[on_host(), host()]);
        assert_eq!(phone.sync(true, &both(), vec![ack()]), [build()]);
        assert_eq!(phone.told(), build());

        let reset = Phone::with(&[on_host(), host()]);
        let mut dialed = 0;
        let guard = || Err::<(), _>("reset");
        tell_all(&reset.store(), guard, true, &both(), |_| {
            dialed += 1;
            Desk::default().dial()
        });
        assert_eq!((dialed, reset.told()), (0, vec![]));
    }

    /// One computer that can't be told does not keep the next from hearing,
    /// and one the sync could not reach is not waited for again.
    #[test]
    fn each_computer_is_told_on_its_own() {
        let desktop = HubEntry {
            id: "SHA256:desktop".into(),
            ..on_host()
        };
        let with = |of_desktop| [of_desktop, registered(LAPTOP), registered(HOST)];
        let hubs = [desktop, on_host(), host()];

        let silent = with(registered("SHA256:desktop"));
        let sent = Phone::with(&hubs).sync(true, &silent, vec![ack(), answer(true)]);
        assert_eq!(sent, [build(), build()]);

        let away = with(failed("SHA256:desktop", SyncCode::ComputerUnreachable));
        let phone = Phone::with(&hubs);
        let sent = phone.sync(true, &away, vec![answer(true), answer(true)]);
        assert_eq!((sent, phone.told()), (vec![build()], build()));
    }
}
