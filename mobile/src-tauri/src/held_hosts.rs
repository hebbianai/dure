//! Tells each computer which full Hosts this phone reaches by itself (#2247):
//! it is paired with the hub each of them runs. The computer lists the agents on
//! those Hosts too. By the list it knows which phone a Host has, and it leaves
//! out an alert the Host says this phone already has
//! (`dure_hub_protocol::held_hosts`).
//!
//! # What it names
//!
//! Every Host this phone is paired with, until it forgets it: whether or not it
//! takes alerts there, and whether or not the Host answers now. But only as a box
//! the computer named itself. So no computer hears of a Host it doesn't reach.
//! It says as well which of the named boxes are certainly none of its Hosts
//! ([`not_held_on`]). So a computer can tell "this phone isn't paired there" from
//! "it can't tell".
//!
//! # When it is sent
//!
//! With every push sync, after the registrations, on a system without alerts too
//! ([`tell_all`]): as the app comes to the front, and once the phone paired with
//! or forgot a hub. The list is whole each time, so a run that waits gives way to a
//! newer one ([`Turns`]).
//!
//! A computer that names boxes gets an answer each time. One that names none but
//! may have a list naming a Host ([`HubEntry::told_hosts`]) gets the empty one,
//! until it says it has it. Any other is not asked for nothing.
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
use dure_hub_protocol::catalog::HubBox;
use dure_hub_protocol::frame::MAX_HELLO_BYTES;
use dure_hub_protocol::held_hosts::{self, HeldHost};
use dure_hub_protocol::hello::HubRequest;
use dure_hub_protocol::offer::HostMachine;
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, PoisonError};

/// One run after the other, so the last list a computer hears is the last one.
///
/// Nobody waits for a run, and a computer that is off takes its time. So a run
/// that waits gives way to a newer one, which has all that it would say.
pub(crate) struct Turns {
    newest: AtomicU64,
    turn: Mutex<()>,
}

impl Turns {
    pub(crate) const fn new() -> Self {
        Self {
            newest: AtomicU64::new(0),
            turn: Mutex::new(()),
        }
    }

    /// The place of one more run, behind every other.
    pub(crate) fn place(&self) -> u64 {
        self.newest.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// `run`, once those before it are over, unless it isn't the newest then.
    pub(crate) fn take(&self, place: u64, run: impl FnOnce()) {
        let _turn = self.turn.lock().unwrap_or_else(PoisonError::into_inner);
        if self.newest.load(Ordering::Relaxed) == place {
            run();
        }
    }
}

/// Tells every computer in the list at `store` that takes it which of its
/// boxes this phone holds. `outcomes` is how each hub met the push sync before
/// this, where there was one. `guard` refuses to write once the device was
/// reset, and `dial` opens one fresh connection to a computer.
pub(crate) fn tell_all<S: Read + Write, G, E>(
    store: &Path,
    guard: impl Fn() -> Result<G, E>,
    outcomes: &[HubPushOutcome],
    mut dial: impl FnMut(&HubEntry) -> Result<S, HubClientError>,
) {
    // Read after the registrations: a hub forgotten meanwhile is held no more.
    let Ok(document) = hub_store::load(store) else {
        return;
    };
    let away = |computer: &HubEntry| {
        let mut outcomes = outcomes.iter();
        outcomes.any(|outcome| {
            outcome.id == computer.id && outcome.code == Some(SyncCode::ComputerUnreachable)
        })
    };
    for computer in document.hubs.iter().filter(|hub| hub.held_hosts) {
        let held = held_on(computer, &document.hubs);
        let not_held = not_held_on(computer, &document.hubs, &held);
        let news = !computer.boxes.is_empty() || !computer.told_hosts.is_empty();
        // One the sync just failed to reach would only be waited for again.
        if !news || away(computer) {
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
        match tell(computer, held.clone(), not_held, &mut dial) {
            Ok(true) => {
                keep();
            }
            Ok(false) => {}
            Err(detail) => eprintln!("A computer was not told of this phone's Hosts: {detail}"),
        }
    }
}

/// The boxes of `computer` on the account of one of `hubs` that is a Host's own,
/// and who this phone is there.
fn held_on(computer: &HubEntry, hubs: &[HubEntry]) -> Vec<HeldHost> {
    computer
        .boxes
        .iter()
        .filter_map(|on| {
            hubs.iter().find_map(|hub| {
                let holds = hub.account.as_ref()?.is_account_of(&on.account);
                holds.then_some(HeldHost {
                    box_id: on.box_id.clone(),
                    device_id: hub.device_id.clone()?,
                })
            })
        })
        .collect()
}

/// The most that the boxes this phone isn't paired with take in a greeting.
const MOST_NOT_HELD_BYTES: usize = 2 * 1024;
/// What else is in one besides both lists: the token, and the request's frame.
const REST_OF_A_GREETING: usize = 1024;

/// How long `value` is in a greeting.
fn written(value: &(impl serde::Serialize + ?Sized)) -> usize {
    serde_json::to_vec(value).map_or(MAX_HELLO_BYTES, |bytes| bytes.len())
}

/// The boxes of `computer` that this phone certainly isn't paired with, as far as
/// a greeting has room for them beside `held`. It says nothing of the others,
/// which is always safe.
///
/// "I can't tell" is not "no". A Host that is the box may not have said yet who
/// this phone is there. And one that is none of the computer's boxes may be any of
/// the same user: it matches no more once the server got new host keys.
fn not_held_on(computer: &HubEntry, hubs: &[HubEntry], held: &[HeldHost]) -> Vec<String> {
    let taken = REST_OF_A_GREETING + written(held);
    let mut room = MOST_NOT_HELD_BYTES.min(MAX_HELLO_BYTES.saturating_sub(taken));
    let hosts = || hubs.iter().filter_map(|hub| hub.account.as_ref());
    let is_a_box = |host: &HostMachine| {
        let mut boxes = computer.boxes.iter();
        boxes.any(|on| host.is_account_of(&on.account))
    };
    let may_be = |on: &&HubBox| {
        hosts().any(|host| {
            host.is_account_of(&on.account) || host.user == on.account.user && !is_a_box(host)
        })
    };
    let others = computer.boxes.iter().filter(|on| !may_be(on));
    others
        .filter_map(|on| {
            room = room.checked_sub(written(&on.box_id) + 1)?;
            Some(on.box_id.clone())
        })
        .collect()
}

/// Whether the computer keeps `hosts` from now on.
fn tell<S: Read + Write>(
    computer: &HubEntry,
    hosts: Vec<HeldHost>,
    not_held: Vec<String>,
    dial: &mut impl FnMut(&HubEntry) -> Result<S, HubClientError>,
) -> Result<bool, String> {
    let mut stream = dial(computer).map_err(|error| error.to_string())?;
    let request = HubRequest::HeldHostsV1 { hosts, not_held };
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
    use dure_hub_protocol::held_hosts::HubHeldHostsResult;

    /// The app comes to the front again and again while a computer is off: the
    /// run under way ends, and of those that waited only the newest is made.
    #[test]
    fn a_run_that_waits_gives_way_to_a_newer_one() {
        let turns = Turns::new();
        let made = Mutex::new(Vec::new());
        let (under_way, started) = std::sync::mpsc::channel();
        let (go_on, wait) = std::sync::mpsc::channel::<()>();
        std::thread::scope(|scope| {
            let (turns, made) = (&turns, &made);
            let first = turns.place();
            scope.spawn(move || {
                turns.take(first, || {
                    under_way.send(()).unwrap();
                    wait.recv().unwrap();
                    made.lock().unwrap().push(first);
                });
            });
            started.recv().unwrap();
            for place in [turns.place(), turns.place(), turns.place()] {
                scope.spawn(move || turns.take(place, || made.lock().unwrap().push(place)));
            }
            go_on.send(()).unwrap();
        });
        assert_eq!(*made.lock().unwrap(), [1, 4]);
        let next = turns.place();
        turns.take(next, || made.lock().unwrap().push(next));
        assert_eq!(*made.lock().unwrap(), [1, 4, 5]);
    }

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
            offline_since_unix_ms: None,
            direct_hosts: None,
        }
    }

    /// A computer that takes the list and reaches `boxes`.
    fn laptop(boxes: &[(&str, HostMachine)]) -> HubEntry {
        let boxes = boxes.iter().map(|(box_id, account)| HubBox {
            box_id: (*box_id).into(),
            box_label: None,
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
        fn sync(&self, outcomes: &[HubPushOutcome], replies: Vec<Vec<u8>>) -> Vec<Vec<HeldHost>> {
            let said = self.says(outcomes, replies).into_iter();
            said.map(|(hosts, _)| hosts).collect()
        }
        /// Those, each with the boxes it says it doesn't hold.
        fn says(
            &self,
            outcomes: &[HubPushOutcome],
            replies: Vec<Vec<u8>>,
        ) -> Vec<(Vec<HeldHost>, Vec<String>)> {
            let mut desk = Desk::answering(replies);
            let guard = || Ok::<_, ()>(());
            tell_all(&self.store(), guard, outcomes, |_| desk.dial());
            let sent = desk.requests().into_iter().map(|request| match request {
                HubRequest::HeldHostsV1 { hosts, not_held } => (hosts, not_held),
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
        let said = phone.says(&both(), vec![answer(true)]);
        let not_held = vec!["ssh:root".into(), "ssh:gate".into()];
        assert_eq!((said, phone.told()), (vec![(held.clone(), not_held)], held));
    }

    /// The server got new host keys after the pairing. The phone can't tell it from
    /// another server of the same user, so it doesn't say that it isn't there.
    #[test]
    fn a_host_with_new_keys_is_not_denied() {
        let new_keys = laptop(&[("ssh:build", account("dev", &['N']))]);
        let phone = Phone::with(&[new_keys, host()]);
        let said = phone.says(&both(), vec![answer(true)]);
        assert_eq!(said, [(vec![], vec![])]);
    }

    /// The Hosts go first, and what doesn't fit beside them stays unsaid.
    #[test]
    fn the_boxes_it_does_not_hold_never_cost_the_request() {
        let long = |index: usize| format!("{index:02}{}", "b".repeat(900));
        let ids: Vec<String> = (0..12).map(long).collect();
        let of = |user: &'static str, ids: &[String]| -> Vec<_> {
            let ids = ids.iter();
            ids.map(|id| (id.clone(), account(user, &['A']))).collect()
        };
        for (held, others, fits) in [(0, 4, 2), (6, 4, 1), (7, 4, 0)] {
            let boxes = [of("dev", &ids[..held]), of("ops", &ids[8..8 + others])].concat();
            let boxes: Vec<_> = boxes
                .iter()
                .map(|(id, account)| (id.as_str(), account.clone()))
                .collect();
            let phone = Phone::with(&[laptop(&boxes), host()]);
            let said = phone.says(&both(), vec![answer(true)]);
            let [(hosts, not_held)] = &said[..] else {
                panic!("one request: {}", said.len());
            };
            assert_eq!((hosts.len(), not_held.len()), (held, fits), "{held}");
            let framed = dure_hub_protocol::hello::encode_phone_hello_for(
                &"t".repeat(512),
                HubRequest::HeldHostsV1 {
                    hosts: hosts.clone(),
                    not_held: not_held.clone(),
                },
            );
            assert!(framed.is_ok(), "{held}");
        }
    }

    /// Whatever became of this phone's alerts at the Host: registered, refused,
    /// out of reach, turned off, or a system that has none. The phone is paired
    /// with it all the same, and the Host itself says which alerts it sent.
    #[test]
    fn a_host_is_named_whether_or_not_it_alerts_this_phone() {
        let with = |of_host| [registered(LAPTOP), of_host];
        for outcomes in [
            &both()[..],
            &with(failed(HOST, SyncCode::SetupPending)),
            &with(failed(HOST, SyncCode::ComputerUnreachable)),
            &[registered(LAPTOP)],
            &[],
        ] {
            let phone = Phone::with(&[on_host(), host()]);
            let sent = phone.sync(outcomes, vec![answer(true)]);
            assert_eq!((sent, phone.told()), (vec![build()], build()));
        }
    }

    /// The computer matches the Host by who this phone is there, which the Host
    /// said on a first connection. A hub that is a computer's is no Host.
    #[test]
    fn a_host_that_did_not_say_who_this_phone_is_there_is_not_named() {
        let unknown = HubEntry {
            device_id: None,
            ..host()
        };
        let computer = HubEntry {
            account: None,
            ..host()
        };
        // Of the first it can't say yet that it isn't paired there.
        for (other, not_held) in [(unknown, vec![]), (computer, vec!["ssh:build".into()])] {
            let phone = Phone::with(&[on_host(), other]);
            let said = phone.says(&both(), vec![answer(true)]);
            assert_eq!((said, phone.told()), (vec![(vec![], not_held)], vec![]));
        }
    }

    /// A computer that predates the list or went back to such a build, or that
    /// names no box, is not asked: it would cost each sync a connection.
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
        for computer in [before, went_back, laptop(&[])] {
            let phone = Phone::with(&[computer, host()]);
            let sent = phone.sync(&both(), vec![answer(true)]);
            assert_eq!(sent, Vec::<Vec<HeldHost>>::new());
        }
    }

    /// Once the phone left the last Host, the computer hears so, again on each
    /// sync until it says it has it, and then no more.
    #[test]
    fn the_last_host_left_is_told_until_the_computer_has_it() {
        let phone = Phone::with(&[on_host(), host()]);
        assert_eq!(phone.sync(&both(), vec![answer(true)]), [build()]);

        // The computer names no box now, so nothing but this is left to say.
        phone.edit(|hubs| {
            hubs.retain(|hub| hub.id != HOST);
            hubs.iter_mut().for_each(|hub| hub.boxes.clear());
        });
        // On a system without alerts.
        let left = |replies| phone.sync(&[], replies);
        for lost in [answer(false), ack()] {
            assert_eq!(left(vec![lost]), [vec![]]);
            assert_eq!(phone.told(), build());
        }
        assert_eq!(left(vec![answer(true)]), [vec![]]);
        assert_eq!(left(vec![answer(true)]), Vec::<Vec<HeldHost>>::new());
    }

    /// The computer may have kept a list whose answer was lost: it counts as
    /// told. What this phone could not note would never be taken back, so it is
    /// not sent.
    #[test]
    fn a_list_is_noted_before_it_is_sent_or_not_sent() {
        let phone = Phone::with(&[on_host(), host()]);
        assert_eq!(phone.sync(&both(), vec![ack()]), [build()]);
        assert_eq!(phone.told(), build());

        let reset = Phone::with(&[on_host(), host()]);
        let mut dialed = 0;
        let guard = || Err::<(), _>("reset");
        tell_all(&reset.store(), guard, &both(), |_| {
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
        let sent = Phone::with(&hubs).sync(&silent, vec![ack(), answer(true)]);
        assert_eq!(sent, [build(), build()]);

        let away = with(failed("SHA256:desktop", SyncCode::ComputerUnreachable));
        let phone = Phone::with(&hubs);
        let sent = phone.sync(&away, vec![answer(true), answer(true)]);
        assert_eq!((sent, phone.told()), (vec![build()], build()));
    }
}
