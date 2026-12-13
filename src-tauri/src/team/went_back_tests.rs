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
