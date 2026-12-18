//! A host that went back (`went_back.rs`): what the app decides, sends and
//! tells.

use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use dure_hub_client::team::TeamHost;
use dure_team::identity::{Change, LogEntry, LogHead, PublicKey};

use super::super::client::{quit, Called, Calls, DeviceClient, Signer, Watching};
use super::super::log_host::{Asked, LogHost};
use super::super::membership::{Reading, Why};
use super::super::test_host::{principal, Member, Organization, OWNER};
use super::{start_delay, SendBack};

/// Apps that decide in the same second begin apart: the delay comes from
/// the device's key, and stays the same for one decision.
#[test]
fn the_start_is_spread_by_the_device() {
    let first = Organization::new();
    let second = Organization::new();
    let organization = first.id();
    let head = first.head();
    let mine = start_delay(&first.member.kept.joined().device_key, organization, head);
    assert_eq!(
        mine,
        start_delay(&first.member.kept.joined().device_key, organization, head)
    );
    let theirs = start_delay(&second.member.kept.joined().device_key, organization, head);
    assert_ne!(mine, theirs);
    assert!(mine < std::time::Duration::from_secs(30));
    assert_ne!(
        mine,
        start_delay(
            &first.member.kept.joined().device_key,
            organization,
            LogHead::START
        )
    );
}

fn on(member: &Member, host: &LogHost) -> DeviceClient {
    DeviceClient::with_calls(member.organizations.clone(), Box::new(host.clone()))
}

/// People with keys no device holds, let in after the log's entries.
fn let_in(organization: &mut Organization, count: usize) {
    let mut certified = 0;
    for nth in 40..=u8::MAX {
        if certified == count {
            break;
        }
        let Ok(key) = PublicKey::from_bytes([nth; 32]) else {
            continue;
        };
        let (id, handle) = (format!("prn-q{nth}"), format!("q{nth}"));
        organization.certify(&id, key, "organization.member", &handle);
        certified += 1;
    }
}

/// Another entry at the number after `log`'s newest, by the owner.
fn another_after(organization: &Organization, log: &[LogEntry]) -> LogEntry {
    let newest = log.last().unwrap();
    let head = LogHead {
        seq: newest.statement.seq,
        hash: newest.hash(organization.id()).unwrap(),
    };
    let zed = *organization.owner.1.device();
    organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        head,
        Change::Member {
            by: principal(OWNER),
            member: dure_team::identity::Member {
                principal: principal("prn-zed"),
                person_key: zed,
                role: dure_team::id::RoleName::new("organization.member").unwrap(),
                handle: dure_team::id::Handle::new("zed").unwrap(),
                display_name: "zed".into(),
            },
        },
    )
}

/// Long after any start.
fn later() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

/// The app followed five entries; the host was put back to its first three.
fn put_back_to_three() -> (Organization, LogHost, DeviceClient) {
    let mut organization = Organization::new();
    let_in(&mut organization, 3);
    let kept = organization.member.kept.clone();
    let host = LogHost::new(organization.id(), &organization.log, 50);
    assert_eq!(
        on(&organization.member, &host).follow(&kept),
        Ok(Reading::Read { head: 5 })
    );
    host.put_back(&organization.log[..3]);
    quit(&organization.member.organizations);
    let again = on(&organization.member, &host);
    assert_eq!(
        again.follow(&kept),
        Ok(Reading::Broken {
            head: 3,
            why: Why::Behind
        })
    );
    host.asked_after();
    (organization, host, again)
}

/// D0 4.7 rule 3: a host put back from an older copy gets what it lost from
/// the app, entry by entry and in order, once its time came; then the app
/// reads to the end again, and nothing is left to tell.
#[test]
fn a_host_put_back_gets_back_what_it_lost() {
    let (organization, host, again) = put_back_to_three();
    let kept = &organization.member.kept;
    let restored = again.restored(kept).unwrap().unwrap();
    assert!(restored.sending && !restored.cannot_tell && restored.lost.is_empty());
    let delay = start_delay(
        &kept.joined().device_key,
        organization.id(),
        LogHead {
            seq: 3,
            hash: organization.log[2].hash(organization.id()).unwrap(),
        },
    );
    if delay > Duration::from_secs(1) {
        assert!(matches!(
            again.send_back(kept, Instant::now()),
            Ok(SendBack::Wait(_))
        ));
    }
    assert!(host.changes().is_empty());

    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Sent(2)));
    assert_eq!(host.log(), organization.log);
    assert_eq!(host.changes(), [Asked::Extend(4), Asked::Extend(5)]);
    assert_eq!(again.follow(kept), Ok(Reading::Read { head: 5 }));
    assert_eq!(again.restored(kept).unwrap(), None);
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Done));
}

/// Another app gave the host the next entry first: this one stops without
/// a command, reads, and sends only what is still missing.
#[test]
fn another_app_ahead_stops_the_sending_without_a_command() {
    let (organization, host, again) = put_back_to_three();
    let kept = &organization.member.kept;
    host.put_back(&organization.log[..4]);
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Stopped));
    assert!(host.changes().is_empty());
    assert_eq!(
        again.follow(kept),
        Ok(Reading::Broken {
            head: 4,
            why: Why::Behind
        })
    );
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Sent(1)));
    assert_eq!(host.changes(), [Asked::Extend(5)]);
    assert_eq!(host.log(), organization.log);
}

/// While the app sends, the host took another history at the next number
/// (lead's ruling on #1402): nothing of the old decision goes to it, and a
/// reading decides anew.
#[test]
fn a_third_history_while_sending_stops_it_at_once() {
    let (organization, host, again) = put_back_to_three();
    let kept = &organization.member.kept;
    let other = another_after(&organization, &organization.log[..3]);
    let third = [organization.log[..3].to_vec(), vec![other]].concat();
    host.put_back(&third);
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Stopped));
    assert!(host.changes().is_empty());
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Done));
    // The next reading finds another history and follows it: the app's own
    // entries 4 and 5 are kept beside it, and given to the host only to keep
    // beside its log, never as entries of it.
    assert_eq!(again.follow(kept), Ok(Reading::Read { head: 4 }));
    let restored = again.restored(kept).unwrap().unwrap();
    assert!(!restored.sending && !restored.lost.is_empty());
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Sent(2)));
    assert_eq!(host.changes(), [Asked::KeepBeside(4), Asked::KeepBeside(5)]);
    assert_eq!(host.beside(), organization.log[3..]);
    assert_eq!(host.log(), third);
}

/// The log this app kept is gone (D0 4.1, the lead's condition 1 for PR 3):
/// what the host lost can't be told, and nothing is said to have gone back
/// or sent.
#[test]
fn without_the_kept_log_what_was_lost_can_t_be_told() {
    let mut organization = Organization::new();
    let_in(&mut organization, 3);
    let kept = organization.member.kept.clone();
    let host = LogHost::new(organization.id(), &organization.log, 50);
    on(&organization.member, &host).follow(&kept).unwrap();
    quit(&organization.member.organizations);
    let directory = organization.member.organizations.directory().to_owned();
    for ending in ["log", "log-journal"] {
        let _ = std::fs::remove_file(directory.join(format!("{}.{ending}", kept.id())));
    }
    host.put_back(&organization.log[..3]);
    let again = on(&organization.member, &host);
    assert_eq!(
        again.follow(&kept),
        Ok(Reading::Broken {
            head: 3,
            why: Why::Behind
        })
    );
    let restored = again.restored(&kept).unwrap().unwrap();
    assert!(restored.cannot_tell && !restored.sending && restored.lost.is_empty());
    assert_eq!(again.send_back(&kept, later()), Ok(SendBack::Done));
    assert!(host.changes().is_empty());
}

/// The record as it is now.
fn progress(organization: &Organization) -> super::super::record::Progress {
    organization
        .member
        .organizations
        .find(organization.id())
        .unwrap()
        .unwrap()
        .joined()
        .progress
        .clone()
}

/// The app followed five entries; the host took another history at entry 4.
fn another_at_four() -> (Organization, LogHost, Vec<LogEntry>) {
    let mut organization = Organization::new();
    let_in(&mut organization, 3);
    let kept = organization.member.kept.clone();
    let host = LogHost::new(organization.id(), &organization.log, 50);
    on(&organization.member, &host).follow(&kept).unwrap();
    let other = another_after(&organization, &organization.log[..3]);
    let theirs = [organization.log[..3].to_vec(), vec![other]].concat();
    host.put_back(&theirs);
    quit(&organization.member.organizations);
    (organization, host, theirs)
}

/// D0 4.1 rules 4 and 5: the app follows the history the host took, its own
/// entries kept beside it, and tells what was lost. The host gets them only
/// to keep beside its log; after a start, what was lost is told again.
#[test]
fn another_history_is_followed_with_the_app_s_own_entries_beside_it() {
    let (organization, host, theirs) = another_at_four();
    let kept = &organization.member.kept;
    let again = on(&organization.member, &host);
    assert_eq!(again.follow(kept), Ok(Reading::Read { head: 4 }));
    let hash = theirs[3].hash(organization.id()).unwrap();
    assert_eq!(progress(&organization).head, LogHead { seq: 4, hash });
    let restored = again.restored(kept).unwrap().unwrap();
    let lost: Vec<_> = restored
        .lost
        .iter()
        .map(|lost| lost.person.handle.as_str())
        .collect();
    assert_eq!(lost.len(), 2, "{lost:?}");
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Sent(2)));
    assert_eq!(host.beside(), organization.log[3..]);
    assert_eq!(host.log(), theirs);

    // After a start, the app still follows that history and tells the same.
    quit(&organization.member.organizations);
    let third = on(&organization.member, &host);
    host.changes();
    assert_eq!(third.follow(kept), Ok(Reading::Read { head: 4 }));
    assert_eq!(third.restored(kept).unwrap().unwrap().lost, restored.lost);
    assert_eq!(progress(&organization).head, LogHead { seq: 4, hash });
    // What the host keeps beside its log already goes again only as done.
    assert_eq!(third.send_back(kept, later()), Ok(SendBack::Done));
    assert!(host.changes().is_empty());
}

/// The lead's condition 3 for PR 3: the cut and what it leaves beside the
/// log are one write. A stop after it and before the record moved loses
/// nothing: the next start finds the app's own history beside the log, and
/// the next reading moves the record.
#[test]
fn a_stop_between_the_cut_and_the_record_loses_nothing() {
    let (organization, host, theirs) = another_at_four();
    let kept = &organization.member.kept;
    let before = progress(&organization);
    assert!(super::super::record::tests::stopping_at(
        "held saved",
        || {
            let _ = on(&organization.member, &host).follow(kept);
        }
    ));
    // The record did not move.
    assert_eq!(progress(&organization).head, before.head);

    quit(&organization.member.organizations);
    let again = on(&organization.member, &host);
    assert_eq!(again.follow(kept), Ok(Reading::Read { head: 4 }));
    let hash = theirs[3].hash(organization.id()).unwrap();
    assert_eq!(progress(&organization).head, LogHead { seq: 4, hash });
    let restored = again.restored(kept).unwrap().unwrap();
    assert!(!restored.cannot_tell && restored.lost.len() == 2);
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Sent(2)));
    assert_eq!(host.beside(), organization.log[3..]);
}

/// D0 4.1 rule 5: an app that follows a host which keeps another history
/// beside its log reads it too, and a message signed on that history is
/// judged on it.
#[test]
fn a_message_signed_on_a_history_kept_beside_the_log_is_judged_on_it() {
    use super::super::test_host::{conversation, signed};
    use dure_team::conversation::ConversationKind;
    let mut organization = Organization::new();
    let two = organization.log.clone();
    let beside = another_after(&organization, &two);
    let_in(&mut organization, 1);
    let host = LogHost::new(organization.id(), &organization.log, 50);
    host.keep(std::slice::from_ref(&beside));
    let joined = organization.member.kept.joined();
    host.certify(
        dure_team::identity::Signed::sign(
            dure_team::identity::MemberDevice {
                principal: joined.principal.clone(),
                device: joined.device.clone(),
                device_key: joined.device_key,
                device_kind: dure_team::id::DeviceKind::new(dure_team::id::DeviceKind::DESKTOP)
                    .unwrap(),
                keystore_class: joined.keystore_class.clone(),
            },
            organization.id(),
            &organization.member.keys,
            organization.member.keys.person(),
        )
        .unwrap(),
    );
    let kept = &organization.member.kept;
    let client = on(&organization.member, &host);
    assert_eq!(client.follow(kept), Ok(Reading::Read { head: 3 }));

    let channel = conversation(ConversationKind::Channel);
    let head = LogHead {
        seq: 3,
        hash: beside.hash(organization.id()).unwrap(),
    };
    let message = signed(&organization, &channel, head, 1, "hi", None);
    // Judged on that history at every reading, and what it shows is saved
    // with the rest: who is in is told each time.
    for _ in 0..3 {
        let checked = client
            .check_messages(kept, &channel, vec![message.clone()], None)
            .unwrap();
        assert_eq!(checked.shown.len(), 1);
        assert!(matches!(
            checked.shown[0],
            super::super::messages::Shown::Signed { .. }
        ));
        assert_eq!(client.follow(kept), Ok(Reading::Read { head: 3 }));
        assert!(!client.people(kept).unwrap().is_empty());
    }
}

/// Whose call reaches the host next, by a clock of the test's own: an app's
/// calls each take it the same time, and the app whose time is the earliest
/// goes next. The same calls meet in the same order on any machine, however
/// busy it is.
struct Turns {
    /// When each app calls next. One without a time waits for nobody.
    next: Mutex<Vec<Option<usize>>>,
    moved: Condvar,
}

impl Turns {
    fn take<T>(&self, app: usize, takes: usize, call: impl FnOnce() -> T) -> T {
        let mut next = self.next.lock().unwrap();
        if next[app].is_none() {
            drop(next);
            return call();
        }
        let first = |next: &Vec<Option<usize>>| {
            let times = next.iter().enumerate();
            times.filter_map(|(nth, at)| Some(((*at)?, nth))).min()
        };
        next = self
            .moved
            .wait_while(next, |next| first(next).is_some_and(|(_, nth)| nth != app))
            .unwrap();
        let answered = call();
        next[app] = next[app].map(|at| at + takes);
        self.moved.notify_all();
        answered
    }
}

/// One app's calls to the host, each in its turn.
struct InTurn {
    host: LogHost,
    turns: Arc<Turns>,
    app: usize,
    call: usize,
}

impl Calls for InTurn {
    fn query(&self, host: &TeamHost, sign: Signer<'_>, query: &[u8]) -> Called {
        self.turns
            .take(self.app, self.call, || self.host.query(host, sign, query))
    }

    fn command(
        &self,
        host: &TeamHost,
        client_id: &str,
        sign: Signer<'_>,
        command: &[u8],
        attestation: &[u8],
    ) -> Called {
        self.turns.take(self.app, self.call, || {
            self.host
                .command(host, client_id, sign, command, attestation)
        })
    }

    fn watch(&self, host: &TeamHost, sign: Signer<'_>, watch: &[u8]) -> Called<Box<dyn Watching>> {
        self.host.watch(host, sign, watch)
    }
}

/// An app that is done, or that failed, keeps no other waiting.
struct Leaves<'a>(&'a Turns, usize);

impl Drop for Leaves<'_> {
    fn drop(&mut self) {
        if let Ok(mut next) = self.0.next.lock() {
            next[self.1] = None;
        }
        self.0.moved.notify_all();
    }
}

/// The lead's ruling on #1402: apps that decide at once give a host back
/// what it lost about once each entry, not once each app. Eight apps decide
/// in the same moment, and each sends from its own thread, beginning apart
/// as the delay from each device's key spreads them. The host ends with
/// exactly the lost entries, in order, once; and it is asked to take each of
/// them about once.
///
/// The apps here share one record and one device, so the test spreads their
/// beginnings itself, by its own clock ([`Turns`]): the first few send at
/// the same time, and the later ones find nothing left to give. Apps that
/// began in the very same instant and went at the same pace would each send
/// every entry: each asks whether the host has it before any of them gave it.
#[test]
fn apps_that_decide_at_once_give_a_host_back_its_entries_about_once() {
    const APPS: usize = 8;
    const LOST: usize = 10;
    /// How far apart the apps begin and how long one call takes, by the
    /// test's clock. An app alone needs two calls an entry: 60 in all.
    const APART: usize = 20;
    const CALL: usize = 3;
    let mut organization = Organization::new();
    let_in(&mut organization, LOST);
    let kept = organization.member.kept.clone();
    let host = LogHost::new(organization.id(), &organization.log, 50);
    on(&organization.member, &host).follow(&kept).unwrap();
    host.put_back(&organization.log[..2]);
    let turns = Arc::new(Turns {
        next: Mutex::new(vec![None; APPS]),
        moved: Condvar::new(),
    });
    let apps: Vec<DeviceClient> = (0..APPS)
        .map(|app| {
            quit(&organization.member.organizations);
            let calls = InTurn {
                host: host.clone(),
                turns: Arc::clone(&turns),
                app,
                call: CALL,
            };
            let organizations = organization.member.organizations.clone();
            let app = DeviceClient::with_calls(organizations, Box::new(calls));
            app.follow(&kept).unwrap();
            app
        })
        .collect();
    host.changes();

    *turns.next.lock().unwrap() = (0..APPS).map(|app| Some(APART * app)).collect();
    std::thread::scope(|scope| {
        for (nth, app) in apps.iter().enumerate() {
            let (kept, turns) = (&kept, &turns);
            scope.spawn(move || {
                let _leaves = Leaves(turns, nth);
                loop {
                    match app.send_back(kept, later()) {
                        Ok(SendBack::Done) => break,
                        Ok(SendBack::Sent(_) | SendBack::Stopped) => {
                            let _ = app.follow(kept);
                        }
                        other => panic!("{other:?}"),
                    }
                }
            });
        }
    });

    assert_eq!(host.log(), organization.log);
    let extends = host
        .changes()
        .into_iter()
        .filter(|asked| matches!(asked, Asked::Extend(_)))
        .count();
    assert!(
        (LOST..=LOST + 2 * APPS).contains(&extends),
        "{extends} commands for {LOST} entries"
    );
    for app in &apps {
        assert_eq!(app.restored(&kept).unwrap(), None);
    }
}

/// The app's own changes are never told as lost; the app still gives them to
/// the host to keep beside its log (the review of 3a).
#[test]
fn the_app_s_own_changes_set_aside_go_to_the_host_though_none_is_told() {
    let organization = Organization::new();
    let two = organization.log.clone();
    // Theo lets Yan in himself, as entry 3.
    let newest = two.last().unwrap();
    let head = LogHead {
        seq: 2,
        hash: newest.hash(organization.id()).unwrap(),
    };
    let own = organization.signed_by(
        &organization.member.keys,
        organization.theo(),
        head,
        Change::Member {
            by: principal("prn-theo"),
            member: dure_team::identity::Member {
                principal: principal("prn-yan"),
                person_key: PublicKey::from_bytes([77; 32]).unwrap(),
                role: dure_team::id::RoleName::new("organization.member").unwrap(),
                handle: dure_team::id::Handle::new("yan").unwrap(),
                display_name: "yan".into(),
            },
        },
    );
    let ours = [two.clone(), vec![own.clone()]].concat();
    let kept = &organization.member.kept;
    let host = LogHost::new(organization.id(), &ours, 50);
    on(&organization.member, &host).follow(kept).unwrap();
    let theirs = [two.clone(), vec![another_after(&organization, &two)]].concat();
    host.put_back(&theirs);
    quit(&organization.member.organizations);
    let again = on(&organization.member, &host);
    assert_eq!(again.follow(kept), Ok(Reading::Read { head: 3 }));
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Sent(1)));
    assert_eq!(host.beside(), [own]);
}

/// The app followed the host from one history to another and back again,
/// and stops between the cut and the record on its second move: the next
/// start finds the history it left last, and finishes the move (the review
/// of 3a).
#[test]
fn after_moving_back_and_forth_a_stop_still_loses_nothing() {
    let (organization, host, theirs) = another_at_four();
    let kept = &organization.member.kept;
    // To the other history, then back to the first.
    assert_eq!(
        on(&organization.member, &host).follow(kept),
        Ok(Reading::Read { head: 4 })
    );
    host.put_back(&organization.log);
    assert_eq!(
        on(&organization.member, &host).follow(kept),
        Ok(Reading::Read { head: 5 })
    );
    // And to the other again, stopped between the cut and the record.
    host.put_back(&theirs);
    quit(&organization.member.organizations);
    assert!(super::super::record::tests::stopping_at(
        "held saved",
        || {
            let _ = on(&organization.member, &host).follow(kept);
        }
    ));
    quit(&organization.member.organizations);
    let again = on(&organization.member, &host);
    assert_eq!(again.follow(kept), Ok(Reading::Read { head: 4 }));
    let hash = theirs[3].hash(organization.id()).unwrap();
    assert_eq!(progress(&organization).head, LogHead { seq: 4, hash });
    assert!(!again.restored(kept).unwrap().unwrap().cannot_tell);
}

/// Neither the kept log nor the history beside it reaches the newest entry
/// the record followed: what the host lost can't be told.
#[test]
fn without_a_history_that_reaches_the_record_what_was_lost_can_t_be_told() {
    let (organization, host, theirs) = another_at_four();
    let kept = &organization.member.kept;
    on(&organization.member, &host).follow(kept).unwrap();
    // Another program followed further than any log this app kept.
    let further = another_after(&organization, &organization.log);
    let head = LogHead {
        seq: further.statement.seq,
        hash: further.hash(organization.id()).unwrap(),
    };
    organization
        .member
        .organizations
        .update_progress(kept, |progress| progress.head = head)
        .unwrap();
    quit(&organization.member.organizations);
    let again = on(&organization.member, &host);
    assert!(matches!(
        again.follow(kept),
        Ok(Reading::Broken {
            why: Why::Behind,
            ..
        })
    ));
    assert!(again.restored(kept).unwrap().unwrap().cannot_tell);
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Done));
    assert!(host
        .changes()
        .iter()
        .all(|asked| !matches!(asked, Asked::Extend(_))));
    assert_eq!(host.log(), theirs);
}

/// The host took a third history after it showed it lacks the next entry
/// and before that entry went: it refuses it, and the turn stops.
#[test]
fn a_host_that_refuses_an_entry_given_back_stops_the_turn() {
    let (organization, host, again) = put_back_to_three();
    let kept = &organization.member.kept;
    let other = another_after(&organization, &organization.log[..3]);
    let third = [organization.log[..3].to_vec(), vec![other]].concat();
    let moved = host.clone();
    host.after_next_query(move || moved.put_back(&third));
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Stopped));
    assert_eq!(host.changes(), [Asked::Extend(4)]);
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Done));
}

/// A reading decides anew while the host is asked whether it lacks the next
/// entry: nothing of the older decision goes after that.
#[test]
fn a_decision_made_while_the_host_is_asked_stops_the_older_one() {
    let (organization, host, again) = put_back_to_three();
    let kept = organization.member.kept.clone();
    let other = another_after(&organization, &organization.log[..3]);
    let third = [organization.log[..3].to_vec(), vec![other]].concat();
    let (asked, answered) = std::sync::mpsc::channel::<()>();
    let (decided, done) = std::sync::mpsc::channel::<()>();
    host.after_next_query(move || {
        asked.send(()).unwrap();
        done.recv().unwrap();
    });
    std::thread::scope(|scope| {
        let sending = scope.spawn(|| again.send_back(&kept, later()));
        answered.recv().unwrap();
        // The host took a third history meanwhile, and a reading decides.
        host.put_back(&third);
        let reader = on(&organization.member, &host);
        let _ = reader.follow(&kept);
        decided.send(()).unwrap();
        assert_eq!(sending.join().unwrap(), Ok(SendBack::Stopped));
    });
    assert!(host
        .changes()
        .iter()
        .all(|asked| !matches!(asked, Asked::Extend(_))));
}

/// The app followed the host to another history, and back to the first one
/// it stops between the cut and the record: the history it left last is the
/// one the record still follows, and the next start finds it.
#[test]
fn a_stop_while_moving_back_finds_the_history_left_last() {
    let (organization, host, theirs) = another_at_four();
    let kept = &organization.member.kept;
    assert_eq!(
        on(&organization.member, &host).follow(kept),
        Ok(Reading::Read { head: 4 })
    );
    // Back to the first history, stopped between the cut and the record.
    host.put_back(&organization.log);
    quit(&organization.member.organizations);
    assert!(super::super::record::tests::stopping_at(
        "held saved",
        || {
            let _ = on(&organization.member, &host).follow(kept);
        }
    ));
    let hash = theirs[3].hash(organization.id()).unwrap();
    assert_eq!(progress(&organization).head, LogHead { seq: 4, hash });

    quit(&organization.member.organizations);
    let again = on(&organization.member, &host);
    assert_eq!(again.follow(kept), Ok(Reading::Read { head: 5 }));
    assert_eq!(progress(&organization).head, organization.head());
    assert!(!again.restored(kept).unwrap().unwrap().cannot_tell);
}

/// Turns of giving back as the app's sender takes them: until nothing is
/// left to give, at most `turns`. Says whether it ended.
fn give_back(app: &DeviceClient, kept: &super::super::record::Kept, turns: usize) -> bool {
    for _ in 0..turns {
        match app.send_back(kept, later()) {
            Ok(SendBack::Done) => return true,
            _ => {
                let _ = app.follow(kept);
            }
        }
    }
    false
}

/// The lead's review of #1773, 1: a host that answers `done` and keeps
/// nothing gets each entry `GIVE_TIMES` a process, and the sender ends.
#[test]
fn a_host_that_keeps_nothing_it_is_given_ends_the_sending() {
    let (organization, host, again) = put_back_to_three();
    let kept = &organization.member.kept;
    host.keep_nothing();
    assert!(give_back(&again, kept, 12));
    let times = super::GIVE_TIMES as usize;
    assert_eq!(
        host.changes(),
        [Asked::Extend(4), Asked::Extend(5)].repeat(times)
    );
    assert_eq!(host.log(), organization.log[..3]);
    // Nothing is given now, and the person is not told it is.
    assert!(again
        .restored(kept)
        .unwrap()
        .is_none_or(|told| !told.sending));

    // So too for what is set aside beside its log.
    let (organization, host, _) = another_at_four();
    let kept = &organization.member.kept;
    host.keep_nothing();
    let app = on(&organization.member, &host);
    assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
    assert!(give_back(&app, kept, 6));
    assert_eq!(host.changes(), [Asked::KeepBeside(4), Asked::KeepBeside(5)]);
}

/// The lead's review, 2: a host that goes from one history to another and
/// back again leaves one history beside the kept log, not one more each time.
#[test]
fn one_history_is_kept_beside_the_log_however_often_the_host_moves() {
    let (organization, host, theirs) = another_at_four();
    let kept = &organization.member.kept;
    let app = on(&organization.member, &host);
    for _ in 0..4 {
        assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
        host.put_back(&organization.log);
        assert_eq!(app.follow(kept), Ok(Reading::Read { head: 5 }));
        host.put_back(&theirs);
    }
    let followed = app.followed(kept).unwrap();
    let beside = super::super::lock(&followed).kept_beside().to_vec();
    assert_eq!(beside, [theirs[3].clone()]);
}

/// The lead's review, 3: a host that serves what it keeps beside its log at
/// every question, whatever it was asked to leave out, ends each reading at
/// once: nothing it brings is new.
#[test]
fn a_host_that_serves_its_beside_entries_again_ends_the_reading() {
    let (organization, host, _) = another_at_four();
    let kept = &organization.member.kept;
    let app = on(&organization.member, &host);
    app.follow(kept).unwrap();
    assert!(give_back(&app, kept, 4));
    host.repeat_beside();
    host.asked_after();
    for _ in 0..3 {
        assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
        assert!(host.asked_after().len() <= 2);
    }
}

/// The lead's review, 4: what is set aside and not yet given goes after a
/// start too: it is worked out from the kept log, not held in memory.
#[test]
fn entries_set_aside_and_not_yet_given_go_after_a_start() {
    let (organization, host, _) = another_at_four();
    let kept = &organization.member.kept;
    assert_eq!(
        on(&organization.member, &host).follow(kept),
        Ok(Reading::Read { head: 4 })
    );
    assert!(host.changes().is_empty());
    quit(&organization.member.organizations);
    let again = on(&organization.member, &host);
    assert_eq!(again.follow(kept), Ok(Reading::Read { head: 4 }));
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Sent(2)));
    assert_eq!(host.beside(), organization.log[3..]);
}

/// The lead's review, 6: what another history lost stays told while that
/// host is behind and gets its entries back, and after.
#[test]
fn what_was_lost_stays_told_while_the_host_is_behind_again() {
    let (organization, host, theirs) = another_at_four();
    let kept = &organization.member.kept;
    let app = on(&organization.member, &host);
    assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
    let lost = app.restored(kept).unwrap().unwrap().lost;
    assert_eq!(lost.len(), 2);
    host.put_back(&theirs[..3]);
    assert!(matches!(
        app.follow(kept),
        Ok(Reading::Broken {
            why: Why::Behind,
            ..
        })
    ));
    let restored = app.restored(kept).unwrap().unwrap();
    assert!(restored.sending);
    assert_eq!(restored.lost, lost);
    assert!(give_back(&app, kept, 6));
    assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
    assert_eq!(app.restored(kept).unwrap().unwrap().lost, lost);
}

/// The lead's review, 7: an entry goes back with the newest certificate the
/// app kept for whom it let in.
#[test]
fn the_newest_certificate_goes_with_an_entry() {
    let organization = Organization::new();
    let joined = organization.member.kept.joined();
    let certified = |device: &str| {
        dure_team::identity::Signed::sign(
            dure_team::identity::MemberDevice {
                principal: joined.principal.clone(),
                device: dure_team::id::DeviceId::new(device).unwrap(),
                device_key: joined.device_key,
                device_kind: dure_team::id::DeviceKind::new(dure_team::id::DeviceKind::DESKTOP)
                    .unwrap(),
                keystore_class: joined.keystore_class.clone(),
            },
            organization.id(),
            &organization.member.keys,
            organization.member.keys.person(),
        )
        .unwrap()
    };
    let (older, newer) = (certified("mdev-theo1"), certified("mdev-theo2"));
    let kept = [older, newer.clone()];
    let devices = super::Devices::of(organization.id(), &organization.member.keys, &kept);
    assert_eq!(devices.of_entry(&organization.log[1]), Some(&newer));
}

/// The lead's review, 8: a refusal the host gives the same entry again ends
/// the attempt; nothing is sent again by it.
#[test]
fn a_refusal_that_would_come_again_ends_the_attempt() {
    let (organization, host, again) = put_back_to_three();
    let kept = &organization.member.kept;
    host.refuse_extend(dure_team::host::Refusal::KeyInUse);
    assert!(again.restored(kept).unwrap().unwrap().sending);
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Stopped));
    // The person is told at once that nothing is given now (the lead's
    // recheck, a note).
    assert!(again
        .restored(kept)
        .unwrap()
        .is_none_or(|told| !told.sending));
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Done));
    assert_eq!(host.changes(), [Asked::Extend(4)]);
}

/// K2's review of #1773, 1: a change the host lost that is made again there
/// is told as lost no more, by the next reading that brings it.
#[test]
fn a_lost_change_made_again_is_told_no_more() {
    let mut organization = Organization::new();
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    let removal = organization.next(organization.removal_of("prn-mina", mina));
    organization.log.push(removal);
    let kept = organization.member.kept.clone();
    let host = LogHost::new(organization.id(), &organization.log, 50);
    on(&organization.member, &host).follow(&kept).unwrap();
    // The host lost the removal, and went on with Zed let in.
    let theirs = [
        organization.log[..3].to_vec(),
        vec![another_after(&organization, &organization.log[..3])],
    ]
    .concat();
    host.put_back(&theirs);
    quit(&organization.member.organizations);
    let app = on(&organization.member, &host);
    assert_eq!(app.follow(&kept), Ok(Reading::Read { head: 4 }));
    let lost = app.restored(&kept).unwrap().unwrap().lost;
    assert!(lost.iter().any(|lost| lost.person.handle == "mina"));
    // An owner removes Mina again there.
    let newest = theirs.last().unwrap();
    let again = organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        LogHead {
            seq: newest.statement.seq,
            hash: newest.hash(organization.id()).unwrap(),
        },
        organization.removal_of("prn-mina", mina),
    );
    host.put_back(&[theirs, vec![again]].concat());
    assert_eq!(app.follow(&kept), Ok(Reading::Read { head: 5 }));
    let told = app.restored(&kept).unwrap();
    assert!(told.is_none_or(|told| told.lost.iter().all(|lost| lost.person.handle != "mina")));
}

/// The lead's recheck of #1773, 1: entries a host refuses to keep beside its
/// log do not go again for that history; once it keeps no more from this
/// member, nothing more goes, and the person is told.
#[test]
fn what_a_host_will_not_keep_beside_its_log_does_not_go_again() {
    let (organization, host, _) = another_at_four();
    let kept = &organization.member.kept;
    host.refuse_keep(dure_team::host::Refusal::Limited {
        limit: dure_team::id::LimitKind::new("member.superseded").unwrap(),
        digest: false,
        until_ms: None,
    });
    let app = on(&organization.member, &host);
    assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
    assert!(give_back(&app, kept, 6));
    assert_eq!(host.changes(), [Asked::KeepBeside(4)]);
    let told = app.restored(kept).unwrap().unwrap();
    assert!(told.set_aside_refused && !told.sending);
    assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
    assert_eq!(app.send_back(kept, later()), Ok(SendBack::Done));
    assert!(host.changes().is_empty());
}

/// The lead's recheck, 3: an entry beside the log longer than the core
/// takes is not held, whatever a host serves.
#[test]
fn an_entry_beside_the_log_longer_than_the_core_takes_is_not_held() {
    let organization = Organization::new();
    let two = organization.log.clone();
    let newest = two.last().unwrap();
    let long = organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        LogHead {
            seq: 2,
            hash: newest.hash(organization.id()).unwrap(),
        },
        Change::Member {
            by: principal(OWNER),
            member: dure_team::identity::Member {
                principal: principal("prn-long"),
                person_key: PublicKey::from_bytes([88; 32]).unwrap(),
                role: dure_team::id::RoleName::new("organization.member").unwrap(),
                handle: dure_team::id::Handle::new("long").unwrap(),
                display_name: "x".repeat(dure_team::conversation::MAX_NAME_BYTES + 1),
            },
        },
    );
    let short = another_after(&organization, &two);
    let host = LogHost::new(organization.id(), &two, 50);
    host.keep(&[long, short]);
    let kept = &organization.member.kept;
    let app = on(&organization.member, &host);
    assert_eq!(app.follow(kept), Ok(Reading::Read { head: 2 }));
    let followed = app.followed(kept).unwrap();
    assert_eq!(super::super::lock(&followed).host_beside_len(), 1);
}

/// K2's recheck of #1773, 3: entries given back to a host that then goes
/// back further, before a reading saw them, go again: a decision made anew
/// forgets what was given.
#[test]
fn entries_given_to_a_host_that_goes_back_again_go_again() {
    let (organization, host, again) = put_back_to_three();
    let kept = &organization.member.kept;
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Sent(2)));
    assert_eq!(host.log(), organization.log);
    // It goes back further, before a reading saw what it was given; the next
    // reading decides anew.
    host.put_back(&organization.log[..2]);
    let _ = again.follow(kept);
    assert!(give_back(&again, kept, 8));
    assert_eq!(host.log(), organization.log);
}

/// K2's recheck, for what is set aside: a host that keeps fewer entries
/// beside its log than it did, as one put back from a copy, gets again what
/// it refused or was given.
#[test]
fn a_host_that_keeps_fewer_beside_its_log_gets_them_again() {
    let (organization, host, _) = another_at_four();
    let kept = &organization.member.kept;
    // Another member's entry it keeps already; this app's it will not keep.
    let elsewhere = another_after(&organization, &organization.log[..4]);
    host.keep(std::slice::from_ref(&elsewhere));
    host.refuse_keep(dure_team::host::Refusal::Limited {
        limit: dure_team::id::LimitKind::new("member.superseded").unwrap(),
        digest: false,
        until_ms: None,
    });
    let app = on(&organization.member, &host);
    assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
    assert!(give_back(&app, kept, 6));
    assert_eq!(host.changes(), [Asked::KeepBeside(4)]);
    // Put back from an older copy, which keeps nothing beside its log and
    // limits no more: the app gives it back what it lost, then its own to
    // keep beside the log again.
    let theirs = host.log();
    host.put_back(&theirs[..3]);
    host.keep_again();
    let _ = app.follow(kept);
    assert!(give_back(&app, kept, 12));
    assert_eq!(host.log(), theirs);
    assert_eq!(host.beside(), organization.log[3..]);
}

/// K2's recheck of #1773, 3, the walk of seed 162: entries given back to a
/// host that goes back to where it was when the app decided, before a reading
/// saw them, go again.
#[test]
fn entries_given_to_a_host_that_goes_back_to_where_it_was_go_again() {
    let (organization, host, again) = put_back_to_three();
    let kept = &organization.member.kept;
    assert_eq!(again.send_back(kept, later()), Ok(SendBack::Sent(2)));
    assert_eq!(host.log(), organization.log);
    // The sender reads after each turn, as here: the host is where it was.
    host.put_back(&organization.log[..3]);
    assert_eq!(
        again.follow(kept),
        Ok(Reading::Broken {
            head: 3,
            why: Why::Behind
        })
    );
    assert!(give_back(&again, kept, 8));
    assert_eq!(host.log(), organization.log);
}

fn limited() -> dure_team::host::Refusal {
    dure_team::host::Refusal::Limited {
        limit: dure_team::id::LimitKind::new("member.superseded").unwrap(),
        digest: false,
        until_ms: None,
    }
}

/// The lead's recheck of #1773, 1: an entry a host refuses to keep beside its
/// log, short of `limited`, does not go again for that history; the next one
/// still goes.
#[test]
fn an_entry_a_host_refuses_to_keep_beside_its_log_does_not_go_again() {
    let (organization, host, _) = another_at_four();
    let kept = &organization.member.kept;
    host.refuse_keep(dure_team::host::Refusal::KindNotAllowed);
    let app = on(&organization.member, &host);
    assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
    assert!(give_back(&app, kept, 8));
    assert_eq!(host.changes(), [Asked::KeepBeside(4), Asked::KeepBeside(5)]);
    assert!(!app.restored(kept).unwrap().unwrap().set_aside_refused);
    assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
    assert_eq!(app.send_back(kept, later()), Ok(SendBack::Done));
    assert!(host.changes().is_empty());
}

/// What another program saved takes the place of what this one read beside
/// the host's log: that is read again before what the host refused goes
/// again.
#[test]
fn another_program_s_save_sends_nothing_the_host_refused_again() {
    let (organization, host, theirs) = another_at_four();
    let kept = &organization.member.kept;
    let elsewhere = another_after(&organization, &organization.log[..4]);
    host.keep(std::slice::from_ref(&elsewhere));
    host.refuse_keep(limited());
    let app = on(&organization.member, &host);
    assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
    assert!(give_back(&app, kept, 6));
    assert_eq!(host.changes(), [Asked::KeepBeside(4)]);
    // Another program saves what it saw, through the host's third entry.
    let mut log = dure_team::identity::MembershipLog::read_by(
        organization.theo(),
        dure_team::identity::Seen::default(),
    );
    let root = kept.joined().root_key;
    log.extend(
        organization.id(),
        &root,
        &organization.member.keys,
        &theirs[..3],
    )
    .unwrap();
    organization
        .member
        .organizations
        .update_progress(kept, |progress| progress.seen = log.seen().clone())
        .unwrap();
    for _ in 0..2 {
        assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
        assert_eq!(app.send_back(kept, later()), Ok(SendBack::Done));
        assert!(host.changes().is_empty());
    }
}

/// The lead's recheck 2 of #1773: the cap of `GIVE_TIMES` holds across every
/// decision. A host put back again and again makes the app decide anew each
/// time, and gets what it lost no more often than that in one process.
#[test]
fn a_host_that_makes_the_app_decide_anew_each_time_gets_an_entry_three_times() {
    let (organization, host, again) = put_back_to_three();
    let kept = &organization.member.kept;
    let times = super::GIVE_TIMES as usize;
    for _ in 0..times {
        assert!(give_back(&again, kept, 8));
        assert_eq!(host.log(), organization.log);
        assert_eq!(again.follow(kept), Ok(Reading::Read { head: 5 }));
        host.put_back(&organization.log[..3]);
        assert!(matches!(
            again.follow(kept),
            Ok(Reading::Broken { head: 3, .. })
        ));
    }
    assert!(give_back(&again, kept, 8));
    assert_eq!(host.log(), organization.log[..3]);
    assert_eq!(
        host.changes(),
        [Asked::Extend(4), Asked::Extend(5)].repeat(times)
    );
    assert!(!again.gives_back(kept));

    // So too for what is set aside: a host put back from an older copy,
    // which keeps nothing beside its log, again and again.
    let (organization, host, theirs) = another_at_four();
    let kept = &organization.member.kept;
    let app = on(&organization.member, &host);
    assert_eq!(app.follow(kept), Ok(Reading::Read { head: 4 }));
    // Each round the host gets back the entry of its log it lost, then the
    // app's own entries to keep beside it; each goes three times in all.
    for round in 0..=times + 1 {
        if round > 0 {
            host.put_back(&theirs[..3]);
            assert!(matches!(
                app.follow(kept),
                Ok(Reading::Broken { head: 3, .. })
            ));
        }
        assert!(give_back(&app, kept, 12));
        let log = if round <= times {
            &theirs[..]
        } else {
            &theirs[..3]
        };
        assert_eq!(host.log(), log, "round {round}");
        let beside = if round < times {
            &organization.log[3..]
        } else {
            &[][..]
        };
        assert_eq!(host.beside(), beside, "round {round}");
    }
    let first = [Asked::KeepBeside(4), Asked::KeepBeside(5)];
    let again = [Asked::Extend(4), Asked::KeepBeside(4), Asked::KeepBeside(5)];
    assert_eq!(
        host.changes(),
        [
            first.to_vec(),
            again.repeat(times - 1),
            vec![Asked::Extend(4)]
        ]
        .concat()
    );
    assert!(!app.gives_back(kept));
}

/// PR 4 of #1402: what the person may sign again of their own changes, as
/// the window shows it, by the names their own log has; a change naming
/// nobody that log let in is not shown.
#[test]
fn what_the_person_may_sign_again_is_shown_by_the_names_their_log_has() {
    use dure_team::identity::{Again, Cannot, Departed, WayBack};

    use super::{Back, CannotWhy, OwnAgain, OwnChange, OwnKind};

    let organization = Organization::new();
    let entries = &organization.log;
    // The host's log as this app reads it: what names each person.
    let mut followed = dure_team::identity::MembershipLog::read_by(
        organization.theo(),
        dure_team::identity::Seen::default(),
    );
    let root = organization.member.kept.joined().root_key;
    followed
        .extend(organization.id(), &root, &organization.member.keys, entries)
        .unwrap();
    let followed = &followed;
    let certificate = |principal_id: &str| {
        entries
            .iter()
            .find_map(|entry| match &entry.statement.change {
                Change::Member { member, .. } if member.principal == principal(principal_id) => {
                    Some(entry.statement.change.clone())
                }
                _ => None,
            })
            .expect("a certificate")
    };
    let removal = |principal_id: &str, person_key: PublicKey| Change::Removal {
        by: principal(OWNER),
        departed: Departed {
            principal: principal(principal_id),
            person_key,
            at_ms: 1,
        },
    };
    let theo = super::Named::of(match &certificate(super::super::test_host::THEO) {
        Change::Member { member, .. } => member,
        _ => unreachable!(),
    });
    let again = Again::Sign {
        changes: vec![
            removal(super::super::test_host::THEO, organization.theo()),
            // Nobody the log let in: not shown.
            removal("prn-nobody", PublicKey::from_bytes([7; 32]).unwrap()),
            certificate(super::super::test_host::THEO),
        ],
        cannot: vec![(certificate(OWNER), Cannot::Taken)],
    };
    let shown = OwnAgain::of(&again, followed);
    let OwnAgain::Sign { changes, cannot } = &shown else {
        panic!("{shown:?}")
    };
    assert_eq!(
        changes
            .iter()
            .map(|change| (
                change.kind,
                change.person.handle.as_str(),
                change.role.is_some()
            ))
            .collect::<Vec<_>>(),
        [
            (OwnKind::Removal, theo.handle.as_str(), false),
            (OwnKind::Admission, theo.handle.as_str(), true),
        ]
    );
    assert_eq!(
        cannot.iter().map(|(_, why)| *why).collect::<Vec<_>>(),
        [CannotWhy::Taken]
    );
    assert!(!shown.is_empty());
    assert!(OwnAgain::of(
        &Again::Sign {
            changes: vec![],
            cannot: vec![]
        },
        followed
    )
    .is_empty());
    let OwnChange { person: ada, .. } = &cannot[0].0;
    assert_eq!(
        OwnAgain::of(
            &Again::NotAnOwner {
                back: Some(WayBack::NewInvite)
            },
            followed
        ),
        OwnAgain::NotAnOwner {
            back: Some(Back::NewInvite)
        }
    );
    assert_eq!(ada.principal, principal(OWNER));
    assert_eq!(OwnAgain::of(&Again::Unread, followed), OwnAgain::Unread);
}

/// The review of PR 4, 5: an admission to a role this build has no prompt
/// words for is shown as one that can't be signed, never signed.
#[test]
fn an_admission_to_an_unknown_role_is_shown_as_unsignable() {
    use dure_team::identity::Again;

    use super::{CannotWhy, OwnAgain};

    let organization = Organization::new();
    let mut followed = dure_team::identity::MembershipLog::read_by(
        organization.theo(),
        dure_team::identity::Seen::default(),
    );
    let root = organization.member.kept.joined().root_key;
    followed
        .extend(
            organization.id(),
            &root,
            &organization.member.keys,
            &organization.log,
        )
        .unwrap();
    let odd = Change::Member {
        by: principal(OWNER),
        member: dure_team::identity::Member {
            principal: principal("prn-odd"),
            person_key: PublicKey::from_bytes([77; 32]).unwrap(),
            role: dure_team::id::RoleName::new("organization.auditor").unwrap(),
            handle: dure_team::id::Handle::new("odd").unwrap(),
            display_name: "Odd".into(),
        },
    };
    let shown = OwnAgain::of(
        &Again::Sign {
            changes: vec![odd],
            cannot: vec![],
        },
        &followed,
    );
    let OwnAgain::Sign { changes, cannot } = shown else {
        panic!("{shown:?}")
    };
    assert!(changes.is_empty());
    assert_eq!(
        cannot.iter().map(|(_, why)| *why).collect::<Vec<_>>(),
        [CannotWhy::UnknownRole]
    );
}
