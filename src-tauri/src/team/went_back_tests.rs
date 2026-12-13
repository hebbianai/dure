//! A host that went back (`went_back.rs`): what the app decides, sends and
//! tells.

use std::time::{Duration, Instant};

use dure_team::identity::{Change, LogEntry, LogHead, PublicKey};

use super::super::client::{quit, DeviceClient};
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
    let checked = client
        .check_messages(kept, &channel, vec![message], None)
        .unwrap();
    assert_eq!(checked.shown.len(), 1);
    assert!(matches!(
        checked.shown[0],
        super::super::messages::Shown::Signed { .. }
    ));
}

/// The lead's ruling on #1402: apps that decide at once give a host back
/// what it lost about once each entry, not once each app. Eight apps decide
/// in the same moment, and each sends from its own thread, beginning apart
/// as the delay from each device's key spreads them. The host ends with
/// exactly the lost entries, in order, once; and it is asked to take each of
/// them about once.
///
/// The apps here share one record and one device, so the test spreads their
/// beginnings itself. Apps that began in the very same instant and went at
/// the same pace would each send every entry: each asks whether the host has
/// it before any of them gave it.
#[test]
fn apps_that_decide_at_once_give_a_host_back_its_entries_about_once() {
    const APPS: usize = 8;
    const LOST: usize = 10;
    let mut organization = Organization::new();
    let_in(&mut organization, LOST);
    let kept = organization.member.kept.clone();
    let host = LogHost::new(organization.id(), &organization.log, 50);
    on(&organization.member, &host).follow(&kept).unwrap();
    host.put_back(&organization.log[..2]);
    let apps: Vec<DeviceClient> = (0..APPS)
        .map(|_| {
            quit(&organization.member.organizations);
            let app = on(&organization.member, &host);
            app.follow(&kept).unwrap();
            app
        })
        .collect();
    host.changes();

    std::thread::scope(|scope| {
        for (nth, app) in apps.iter().enumerate() {
            let kept = &kept;
            scope.spawn(move || {
                std::thread::sleep(Duration::from_millis(40) * nth as u32);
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
