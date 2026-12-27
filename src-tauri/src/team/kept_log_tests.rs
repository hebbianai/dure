//! The membership log kept beside the record (`kept_log.rs`): what a save
//! writes, where a reading starts after a restart, and a host that went back.

use dure_team::conversation::ConversationKind;
use dure_team::id::{DeviceId, DeviceKind, PrincipalId};
use dure_team::identity::{
    Change, DeviceCertificate, LogEntry, LogHead, MemberDevice, MembershipLog, PublicKey, Seen,
    Signed,
};

use super::super::chained::Body;
use super::super::client::quit;
use super::super::keys::OrganizationKeys;
use super::super::membership::{Reading, Why};
use super::super::record::tests::stopping_at;
use super::super::test_host::{
    client, conversation, exactly, lost, opens, page, page_of, principal, refused, revoked, signed,
    Organization, TestHost, OWNER,
};
use super::KeptLog;

/// The certificate of a device of `principal`'s, signed with `keys`.
fn certificate(
    organization: &Organization,
    keys: &OrganizationKeys,
    principal: PrincipalId,
    device: &str,
) -> DeviceCertificate {
    Signed::sign(
        MemberDevice {
            principal,
            device: DeviceId::new(device).unwrap(),
            device_key: *keys.device(),
            device_kind: DeviceKind::new(DeviceKind::DESKTOP).unwrap(),
            keystore_class: organization.member.kept.joined().keystore_class.clone(),
        },
        organization.id(),
        keys,
        keys.person(),
    )
    .unwrap()
}

/// The log as a host serves it, with the certificates of Ada's and Theo's
/// devices beside the entries that let them in: an app that has them asks
/// for none again.
fn certified(organization: &Organization, entries: &[LogEntry]) -> serde_json::Value {
    let ada = certificate(
        organization,
        &organization.owner.1,
        principal(OWNER),
        "mdev-ada1",
    );
    let joined = organization.member.kept.joined();
    let theo = certificate(
        organization,
        &organization.member.keys,
        joined.principal.clone(),
        joined.device.as_str(),
    );
    let mut served = page(entries);
    for (index, entry) in entries.iter().enumerate() {
        let device = match entry.statement.seq {
            1 => &ada,
            2 => &theo,
            _ => continue,
        };
        served["document"]["with"]["entries"][index]["device"] =
            serde_json::to_value(device).unwrap();
    }
    served
}

/// What Theo has seen, reading `entries` from the first.
fn seen_through(organization: &Organization, entries: &[LogEntry]) -> Seen {
    let root = organization.member.kept.joined().root_key;
    let mut log = MembershipLog::read_by(organization.theo(), Seen::default());
    log.extend(organization.id(), &root, &organization.member.keys, entries)
        .unwrap();
    log.seen().clone()
}

/// People with keys no device holds, certified after the log's entries.
fn certify_people(organization: &mut Organization, count: usize, first: u8) {
    let mut certified = 0;
    for nth in first..=u8::MAX {
        if certified == count {
            break;
        }
        let Ok(person) = PublicKey::from_bytes([nth; 32]) else {
            continue;
        };
        let (id, handle) = (format!("prn-p{nth}"), format!("p{nth}"));
        organization.certify(&id, person, "organization.member", &handle);
        certified += 1;
    }
}

fn log_files(organization: &Organization) -> [std::path::PathBuf; 2] {
    let directory = organization.member.organizations.directory();
    let id = organization.member.kept.id();
    [
        directory.join(format!("{id}.log")),
        directory.join(format!("{id}.log-journal")),
    ]
}

/// Where each `members` query asked to go on from.
fn asked_after(host: &TestHost) -> Vec<u64> {
    host.seen()
        .iter()
        .map(|seen| {
            let frame: dure_team::frame::ToHost<dure_team::host::Query> =
                serde_json::from_slice(&seen.frames[0]).unwrap();
            match frame {
                dure_team::frame::ToHost::Query {
                    document: dure_team::host::Query::Members { after, .. },
                    ..
                } => after,
                other => panic!("not a members query: {other:?}"),
            }
        })
        .collect()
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

/// An entry at number 2 other than the log's: another history there.
fn another_second(organization: &Organization) -> dure_team::identity::LogEntry {
    let first = &organization.log[0];
    let head = LogHead {
        seq: 1,
        hash: first.hash(organization.id()).unwrap(),
    };
    let zed = *organization.owner.1.device();
    let change = Change::Member {
        by: principal(OWNER),
        member: dure_team::identity::Member {
            principal: principal("prn-zed"),
            person_key: zed,
            role: dure_team::id::RoleName::new("organization.member").unwrap(),
            handle: dure_team::id::Handle::new("zed").unwrap(),
            display_name: "zed".into(),
        },
    };
    organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        head,
        change,
    )
}

#[test]
fn a_base_and_the_lessons_after_it_make_the_log_and_a_cut_replaces_its_end() {
    let organization = Organization::new();
    let mut log = KeptLog::default();
    assert!(log.changes().is_none());
    log.entries.extend(organization.log.iter().cloned());
    let first = log.changes().unwrap().unwrap();
    log.saved();
    assert!(log.changes().is_none() && !log.has_changes());
    let read = KeptLog::read(None, std::slice::from_ref(&first)).unwrap();
    assert_eq!(read.entries, organization.log);

    // Read again, the log ended after its first entry: the lesson says so.
    log.keep_through(1);
    assert!(log.has_changes());
    let cut = log.changes().unwrap().unwrap();
    let read = KeptLog::read(None, &[first.clone(), cut]).unwrap();
    assert_eq!(read.entries, organization.log[..1]);

    // A lesson past the log it follows is not this app's log.
    let base = serde_json::to_string(&KeptLog::default()).unwrap();
    let past = serde_json::json!({ "after": 1, "entries": [], "devices": [] }).to_string();
    assert!(KeptLog::read(Some(&base), &[past]).is_err());
}

#[test]
fn after_a_restart_the_reading_starts_from_the_kept_log() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    assert_eq!(
        client(&organization.member, &host).follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    let [base, journal] = log_files(&organization);
    assert!(base.exists() || journal.exists());
    assert_ne!(progress(&organization).log.count, 0);

    // A restart: the reading asks from the kept log's newest entry, which
    // the host's page begins with.
    quit(&organization.member.organizations);
    host.then(opens(2, page(&organization.log[1..])));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    assert_eq!(asked_after(&host), [0, 1]);
}

#[test]
fn a_host_that_lost_the_newest_entry_is_found_after_a_restart() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    quit(&organization.member.organizations);
    // The host went back to before entry 2. While it is behind, the app goes
    // by its log, read from its first entry, as before the log was kept;
    // the kept log and the newest entry the record followed stay.
    host.then(opens(2, page(&organization.log[..1])));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Broken {
            head: 1,
            why: Why::Behind
        })
    );
    let [base, journal] = log_files(&organization);
    assert!(base.exists() || journal.exists());
    // Nothing the app saw or followed went back with it.
    assert_eq!(progress(&organization).head, organization.head());
}

#[test]
fn a_host_with_another_entry_at_the_newest_number_is_found_after_a_restart() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    quit(&organization.member.organizations);
    let other = [organization.log[0].clone(), another_second(&organization)];
    host.then(opens(2, page(&other)));
    let again = client(&organization.member, &host);
    // The app follows the history the host took (D0 4.1 rule 4), and tells
    // what it lost: Theo's own admission.
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    let hash = other[1].hash(organization.id()).unwrap();
    assert_eq!(progress(&organization).head, LogHead { seq: 2, hash });
    let restored = again.restored(&organization.member.kept).unwrap().unwrap();
    assert!(restored
        .lost
        .iter()
        .any(|lost| lost.person.handle == "theo"));
}

/// The lead's check: with the kept log's files gone, the newest entry the
/// record keeps still finds a host that went back.
#[test]
fn deleted_log_files_still_let_the_kept_head_find_a_host_that_went_back() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    let before = progress(&organization);
    quit(&organization.member.organizations);
    for file in log_files(&organization) {
        let _ = std::fs::remove_file(file);
    }
    // The log is read from the host's first entry, and it ends at 1.
    host.then(opens(2, page(&organization.log[..1])));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Broken {
            head: 1,
            why: Why::Behind
        })
    );
    // Only the log's chain was cleared: what was seen and the memory stay.
    let after = progress(&organization);
    assert_eq!(after.seen, before.seen);
    assert_eq!(after.head, before.head);
    assert_eq!(after.held, before.held);
}

#[test]
fn a_kept_log_that_is_not_this_app_s_is_cleared_alone_and_read_from_the_host() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    let before = progress(&organization);
    quit(&organization.member.organizations);
    for file in log_files(&organization) {
        if file.exists() {
            std::fs::write(&file, b"{\"not\": \"a link\"}\n").unwrap();
        }
    }
    host.then(opens(2, page(&organization.log)));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    let after = progress(&organization);
    assert_eq!(after.seen, before.seen);
    assert_eq!(after.held, before.held);
    assert_eq!(after.pending, before.pending);
}

#[test]
fn a_reading_that_brought_nothing_new_writes_nothing() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log)), opens(2, page(&[]))],
    );
    let client = client(&organization.member, &host);
    client.follow(&organization.member.kept).unwrap();
    let files =
        |organization: &Organization| log_files(organization).map(|file| std::fs::read(file).ok());
    let (kept_files, before) = (files(&organization), progress(&organization));
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    // The key's use is counted as ever; the log and what was seen are not
    // written again.
    let after = progress(&organization);
    assert_eq!(files(&organization), kept_files);
    assert_eq!(
        (after.log, after.seen, after.head),
        (before.log, before.seen, before.head)
    );
}

#[test]
fn a_log_past_its_bound_is_still_read_and_kept_no_further() {
    let mut organization = Organization::new();
    let kept_count = progress(&organization).log.count;
    for nth in 0_u8..22 {
        let Ok(person) = dure_team::identity::PublicKey::from_bytes([nth + 1; 32]) else {
            continue;
        };
        let (id, handle) = (format!("prn-n{nth}"), format!("n{nth}"));
        organization.certify(&id, person, "organization.member", &handle);
    }
    let host = TestHost::new(
        &organization.member.organizations,
        [
            opens(1, page_of(&organization.log, false)),
            opens(2, page(&[])),
        ],
    );
    let client = client(&organization.member, &host);
    let head = organization.head().seq;
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head })
    );
    // Nothing was kept past the bound; the record still followed it.
    assert_eq!(progress(&organization).log.count, kept_count);
    assert_eq!(progress(&organization).head, organization.head());
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head })
    );
}

#[test]
fn forgetting_drops_the_kept_log_with_the_record() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    let client = client(&organization.member, &host);
    client.follow(&organization.member.kept).unwrap();
    // A base a stop left half written goes too.
    let half = organization
        .member
        .organizations
        .directory()
        .join(".log.stopped.tmp");
    std::fs::write(&half, b"half").unwrap();
    client.forget(&organization.member.kept).unwrap();
    for file in log_files(&organization).iter().chain([&half]) {
        assert!(!file.exists(), "{}", file.display());
    }
}

/// A stop after the log's files were written and before the record: the
/// chain is caught up, and the next reading reads the kept log with what the
/// record has seen, so nothing the log shows is lost.
#[test]
fn a_stop_between_the_log_and_the_record_loses_nothing() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    assert!(stopping_at("held saved", || {
        let _ = client(&organization.member, &host).follow(&organization.member.kept);
    }));
    quit(&organization.member.organizations);
    host.then(opens(2, page(&organization.log[1..])));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    let after = progress(&organization);
    assert_eq!(after.head, organization.head());
    assert_ne!(after.log.count, 0);
    assert_ne!(after.seen, Default::default());
}

/// What reading the kept log again by the core's rules costs at a start: at
/// 1,000 and 7,000 people, at the 12,000 or so where what an app has seen
/// reaches its budget (`membership.rs`, `SEEN_BUDGET`), and at 33,000, past
/// it. Run by hand: `cargo test -p dure --lib
/// team::kept_log::tests::start_up_cost -- --ignored --nocapture`; a release
/// build costs less.
#[test]
#[ignore = "a measurement, run by hand"]
fn start_up_cost() {
    use dure_team::identity::{Membership, MembershipLog, PublicKey, Seen};
    use ring::signature::KeyPair as _;
    use std::time::Instant;

    for people in [1_000_u64, 7_000, 12_000, 33_000] {
        let mut organization = Organization::new();
        for nth in 0..people {
            let mut seed = [1_u8; 32];
            seed[..8].copy_from_slice(&nth.to_le_bytes());
            let pair = ring::signature::Ed25519KeyPair::from_seed_unchecked(&seed).unwrap();
            let bytes: [u8; 32] = pair.public_key().as_ref().try_into().unwrap();
            let key = PublicKey::from_bytes(bytes).unwrap();
            let (id, handle) = (format!("prn-n{nth}"), format!("n{nth}"));
            organization.certify(&id, key, "organization.member", &handle);
        }
        let kept = KeptLog {
            entries: organization.log.clone(),
            ..KeptLog::default()
        };
        let base = serde_json::to_string(&kept).unwrap();
        let started = Instant::now();
        let read = KeptLog::read(Some(&base), &[]).unwrap();
        let parsed = started.elapsed();
        let joined = organization.member.kept.joined();
        let mut log = MembershipLog::read_by(joined.person_key, Seen::default());
        log.extend(
            &joined.organization,
            &joined.root_key,
            &organization.member.keys,
            &read.entries,
        )
        .unwrap();
        let total = started.elapsed();
        let seen = serde_json::to_vec(log.seen()).unwrap().len();
        eprintln!(
            "{people} people: {} entries, {} KiB kept, {} KiB seen; parsed in {parsed:?}, \
             read again in {total:?}",
            log.head().seq,
            base.len() / 1024,
            seen / 1024,
        );
    }
}

/// A log saved before it grew past the bound: what this process read past it
/// stays in memory, and is never swapped for the smaller log on disk.
#[test]
fn a_log_that_grows_past_its_bound_keeps_what_was_read_in_memory() {
    let mut organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    let client = client(&organization.member, &host);
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    let saved = progress(&organization).log;
    assert_ne!(saved.count, 0);
    for nth in 0_u8..22 {
        let Ok(person) = dure_team::identity::PublicKey::from_bytes([nth + 1; 32]) else {
            continue;
        };
        let (id, handle) = (format!("prn-n{nth}"), format!("n{nth}"));
        organization.certify(&id, person, "organization.member", &handle);
    }
    let head = organization.head().seq;
    host.then(opens(2, page(&organization.log[1..])));
    host.then(opens(3, page(&[])));
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head })
    );
    assert_eq!(progress(&organization).log, saved);
    assert_eq!(progress(&organization).head, organization.head());
    // The next reading goes on from what this process holds.
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head })
    );
    assert_eq!(asked_after(&host), [0, 1, head - 1]);
}

/// A certificate of a member's device that a page lacked is asked for again
/// at the next start, from the entry that let the member in; once held, it
/// is not asked for again.
#[test]
fn a_certificate_a_page_lacked_is_asked_for_again_after_a_restart() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    let first = client(&organization.member, &host);
    first.follow(&organization.member.kept).unwrap();
    assert_eq!(first.devices(&organization.member.kept).unwrap(), []);

    quit(&organization.member.organizations);
    host.then(opens(2, certified(&organization, &organization.log)));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    let devices = again.devices(&organization.member.kept).unwrap();
    let whose: Vec<_> = devices
        .iter()
        .map(|d| d.statement.principal.as_str())
        .collect();
    assert_eq!(whose, [OWNER, "prn-theo"]);

    quit(&organization.member.organizations);
    host.then(opens(3, page(&organization.log[1..])));
    let third = client(&organization.member, &host);
    assert_eq!(
        third.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    assert_eq!(third.devices(&organization.member.kept).unwrap().len(), 2);
    assert_eq!(asked_after(&host), [0, 0, 1]);
}

/// What the app has seen may be past the budget a reading lets it grow to:
/// the kept log is read again whole all the same, by the core's rules alone,
/// and nothing is cut or written for it (its effect is in the record
/// already). Entries the log holds add nothing to what a reading counts.
#[test]
fn a_kept_log_is_read_again_whole_when_what_was_seen_is_past_its_budget() {
    let mut organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    let kept_log = organization.log.clone();

    // Elsewhere many more were let in, and this app saw them in a log a host
    // no longer serves: what it saw is past the budget.
    certify_people(&mut organization, 60, 20);
    let saw = seen_through(&organization, &organization.log);
    assert!(serde_json::to_vec(&saw).unwrap().len() > 8 * 1024);
    organization
        .member
        .organizations
        .update_progress(&organization.member.kept, |progress| progress.seen = saw)
        .unwrap();
    let mark = progress(&organization).log;

    for step in 2..4 {
        quit(&organization.member.organizations);
        host.then(opens(step, certified(&organization, &kept_log[1..])));
        let again = client(&organization.member, &host);
        assert_eq!(
            again.follow(&organization.member.kept),
            Ok(Reading::Read { head: 2 })
        );
        assert_eq!(progress(&organization).log, mark);
    }
    assert_eq!(asked_after(&host), [0, 1, 1]);
}

/// The newest entry the record followed is past the kept log, as when
/// another program followed further without keeping it. The kept log does
/// not reach it: the reading starts from the host's first entry, and nothing
/// is saved over the kept files until a log reaches it.
#[test]
fn a_kept_log_short_of_the_record_s_newest_entry_is_not_saved_over_until_one_reaches_it() {
    let mut organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    let mark = progress(&organization).log;
    let two = organization.log.clone();
    certify_people(&mut organization, 1, 9);
    let three = organization.head();
    let saw = seen_through(&organization, &organization.log);
    organization
        .member
        .organizations
        .update_progress(&organization.member.kept, |progress| {
            progress.seen = saw;
            progress.head = three;
        })
        .unwrap();

    // The host went back to entry 2: behind, and the kept files stay.
    quit(&organization.member.organizations);
    host.then(opens(2, certified(&organization, &two)));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Broken {
            head: 2,
            why: Why::Behind
        })
    );
    assert_eq!(progress(&organization).log, mark);
    assert_eq!(progress(&organization).head, three);

    // It has entry 3 again: the log reaches it, and is kept.
    host.then(opens(3, certified(&organization, &organization.log[1..])));
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Read { head: 3 })
    );
    assert_ne!(progress(&organization).log, mark);

    // The next start reads from the kept log: from the entry of the person
    // whose certificate it lacks, the newest.
    quit(&organization.member.organizations);
    host.then(opens(4, page(&organization.log[2..])));
    assert_eq!(
        client(&organization.member, &host).follow(&organization.member.kept),
        Ok(Reading::Read { head: 3 })
    );
    assert_eq!(asked_after(&host), [0, 0, 1, 2]);
}

/// After a restart, a host put back from an older copy (it lost entry 4)
/// on which the owner removed Mina, as its own entry 4. The app reads that
/// log from its first entry with what it has seen: Mina is gone from then
/// on, as before the log was kept. The app follows that history from now on,
/// its own entry 4 kept beside it, and tells what was lost; a post names the
/// host's newest entry and is taken there.
#[test]
fn after_a_restart_a_host_that_went_back_is_read_from_its_first_entry_and_signed_on() {
    use dure_team::host::Command;
    let mut organization = Organization::new();
    let mina = PublicKey::from_bytes([7; 32]).unwrap();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    let at_3 = organization.head();
    let before = organization.log.clone();
    let xena = PublicKey::from_bytes([9; 32]).unwrap();
    organization.certify("prn-xena", xena, "organization.member", "xena");
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    let mark = progress(&organization).log;
    let followed_to = progress(&organization).head;

    let mut theirs = before;
    theirs.push(organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        at_3,
        organization.removal_of("prn-mina", mina),
    ));
    quit(&organization.member.organizations);
    // Asked from Mina's entry, whose certificate the app lacks; the host has
    // another entry 4. Then its log from the first entry.
    host.then(opens(2, certified(&organization, &theirs[2..])));
    host.then(opens(3, certified(&organization, &theirs)));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Read { head: 4 })
    );
    let after = progress(&organization);
    assert!(after.seen.gone().any(|key| key == &mina));
    assert_ne!(after.log, mark);
    assert_ne!(after.head, followed_to);
    let hash = theirs[3].hash(organization.id()).unwrap();
    assert_eq!(after.head, LogHead { seq: 4, hash });
    let restored = again.restored(&organization.member.kept).unwrap().unwrap();
    assert!(restored
        .lost
        .iter()
        .any(|lost| lost.person.handle == "xena"));

    // A post names the host's own newest entry.
    let post = Command::Post {
        conversation: dure_team::id::ResourceId::new("general").unwrap(),
        thread: None,
        body: "hello".into(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: dure_team::id::ClientId::new("c-1").unwrap(),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    let signed = again.sign(
        &organization.member.kept,
        &conversation(ConversationKind::Channel),
        None,
        None,
        post,
        5_000,
    );
    let Ok(Command::Post {
        signed: Some(signed),
        ..
    }) = signed
    else {
        panic!("{signed:?}");
    };
    assert_eq!(signed.log, LogHead { seq: 4, hash });
    assert_eq!(asked_after(&host), [0, 2, 0]);
}

/// After a restart, the kept log alone verifies no message: the log is read
/// first, also for one signed at an entry the kept log holds. Here the host
/// went back to before Theo's entry, and his message is not shown.
#[test]
fn after_a_restart_the_kept_log_alone_verifies_no_message() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    quit(&organization.member.organizations);
    let channel = conversation(ConversationKind::Channel);
    let message = signed(&organization, &channel, organization.head(), 1, "hi", None);
    host.then(opens(2, exactly(page(&[]))));
    host.then(opens(3, certified(&organization, &organization.log[..1])));
    let again = client(&organization.member, &host);
    let checked = again
        .check_messages(&organization.member.kept, &channel, vec![message], None)
        .unwrap();
    assert_eq!(asked_after(&host), [0, 1, 0]);
    assert_eq!(checked.shown, []);
    assert!(checked.conflict);
}

#[test]
fn what_this_process_held_past_the_chain_is_taken_on() {
    let organization = Organization::new();
    let joined = organization.member.kept.joined();
    let theo = certificate(
        &organization,
        &organization.member.keys,
        joined.principal.clone(),
        joined.device.as_str(),
    );
    let disk = |count: usize| KeptLog {
        entries: organization.log[..count].to_vec(),
        ..KeptLog::default()
    };
    let held = |entries: Vec<LogEntry>| KeptLog {
        entries,
        devices: vec![theo.clone()],
        ..KeptLog::default()
    };

    // More than the chain holds, going on from it: taken on.
    let mut chain = disk(1);
    assert!(chain.take_on(held(organization.log.clone())));
    assert_eq!(chain.entries, organization.log);
    assert_eq!(chain.devices, std::slice::from_ref(&theo));
    // The same: nothing to take but what it lacks.
    let mut chain = disk(2);
    assert!(chain.take_on(held(organization.log.clone())));
    assert_eq!(chain.entries, organization.log);
    // Less than the chain holds, or nothing: the chain's own.
    let mut chain = disk(2);
    assert!(!chain.take_on(held(organization.log[..1].to_vec())));
    assert_eq!(chain.entries, organization.log);
    let mut chain = disk(2);
    assert!(!chain.take_on(KeptLog::default()));
    // Another history: not taken.
    let mut chain = disk(2);
    let other = vec![organization.log[0].clone(), another_second(&organization)];
    assert!(!chain.take_on(held(other)));
    assert_eq!(chain.entries, organization.log);
}

/// A reading that failed after the kept log was loaded leaves that log in
/// hand, unread against the host: a message signed at an entry it holds is
/// still judged only after a reading.
#[test]
fn a_message_is_judged_after_a_reading_also_when_the_first_one_failed() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    quit(&organization.member.organizations);
    host.then(lost());
    let again = client(&organization.member, &host);
    assert!(again.follow(&organization.member.kept).is_err());

    // The host went back to before Theo's entry.
    let channel = conversation(ConversationKind::Channel);
    let message = signed(&organization, &channel, organization.head(), 1, "hi", None);
    host.then(opens(2, exactly(page(&[]))));
    host.then(opens(3, certified(&organization, &organization.log[..1])));
    let checked = again
        .check_messages(&organization.member.kept, &channel, vec![message], None)
        .unwrap();
    assert_eq!(checked.shown, []);
    assert!(checked.conflict);
}

/// A stop after the kept log's link and before the record: at the next
/// start, what the log shows and its newest entry are written at once,
/// before any reading of the host, which may fail.
#[test]
fn after_a_stop_between_the_log_and_the_record_the_start_saves_what_was_seen() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    assert!(stopping_at("held saved", || {
        let _ = client(&organization.member, &host).follow(&organization.member.kept);
    }));
    assert_eq!(progress(&organization).head, LogHead::START);
    quit(&organization.member.organizations);
    host.then(lost());
    let again = client(&organization.member, &host);
    assert!(again.follow(&organization.member.kept).is_err());
    let after = progress(&organization);
    assert_eq!(after.head, organization.head());
    assert_eq!(after.seen, seen_through(&organization, &organization.log));
}

/// Another program saved a longer log since this process read through: it
/// is a kept log to this process, not a reading of its own, and the next
/// reading checks it against the host again.
#[test]
fn a_log_another_program_saved_is_checked_again_against_the_host() {
    let mut organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    let this = client(&organization.member, &host);
    this.follow(&organization.member.kept).unwrap();
    let two = organization.log.clone();
    certify_people(&mut organization, 1, 9);

    // The other program, with its own process state.
    quit(&organization.member.organizations);
    host.then(opens(2, certified(&organization, &organization.log[1..])));
    let other = client(&organization.member, &host);
    assert_eq!(
        other.follow(&organization.member.kept),
        Ok(Reading::Read { head: 3 })
    );

    // The host then went back to entry 2: this process finds it.
    host.then(opens(3, exactly(page(&[]))));
    host.then(opens(4, certified(&organization, &two)));
    assert_eq!(
        this.follow(&organization.member.kept),
        Ok(Reading::Broken {
            head: 2,
            why: Why::Behind
        })
    );
    assert_eq!(asked_after(&host), [0, 1, 2, 0]);
}

/// A host that serves the entries the app holds one to a page runs the
/// check out of pages before it shows the app's newest entry: behind, and
/// never a reading that reached the host's end.
#[test]
fn a_check_the_pages_run_out_before_is_behind() {
    let mut organization = Organization::new();
    certify_people(&mut organization, 12, 30);
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    let head = organization.head().seq;

    quit(&organization.member.organizations);
    // Asked from after Theo's entry, as the next person's certificate is the
    // first the app lacks: one entry to a page, always with more. The check
    // runs out of pages at entry 10; the host's log from its first entry
    // then ends at entry 8.
    let one = |step: u64, entry: &LogEntry| opens(step, page_of(std::slice::from_ref(entry), true));
    let served = organization.log[2..10].iter().chain(&organization.log[..8]);
    for (step, entry) in (2..).zip(served) {
        host.then(one(step, entry));
    }
    let again = client(&organization.member, &host);
    let reading = again.follow(&organization.member.kept);
    assert!(
        matches!(
            reading,
            Ok(Reading::Broken {
                why: Why::Behind,
                ..
            })
        ),
        "{reading:?}"
    );
    assert_eq!(progress(&organization).head.seq, head);
}

/// A certificate served with an entry that let in someone else is not taken,
/// and the person that entry let in still lacks one: it is asked for again.
#[test]
fn a_certificate_beside_someone_else_s_entry_is_not_taken() {
    let organization = Organization::new();
    // Theo's certificate beside Ada's entry, and none beside his own: on the
    // first reading, and again after each start.
    let joined = organization.member.kept.joined();
    let theo = certificate(
        &organization,
        &organization.member.keys,
        joined.principal.clone(),
        joined.device.as_str(),
    );
    let mut misplaced = page(&organization.log);
    misplaced["document"]["with"]["entries"][0]["device"] = serde_json::to_value(&theo).unwrap();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, misplaced.clone())],
    );
    let first = client(&organization.member, &host);
    first.follow(&organization.member.kept).unwrap();
    assert_eq!(first.devices(&organization.member.kept).unwrap(), []);
    for step in 2..4 {
        quit(&organization.member.organizations);
        host.then(opens(step, misplaced.clone()));
        let again = client(&organization.member, &host);
        assert_eq!(
            again.follow(&organization.member.kept),
            Ok(Reading::Read { head: 2 })
        );
        assert_eq!(again.devices(&organization.member.kept).unwrap(), []);
    }
    assert_eq!(asked_after(&host), [0, 0, 0]);
}

/// The host is behind, and reading its log from the first entry fails half
/// way, after its first page. The kept log is left as it is: once the host
/// has the newest entry again, nothing is written, and the next start reads
/// from the kept log.
#[test]
fn a_failed_reading_of_a_host_behind_leaves_the_kept_log_as_it_is() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    let mark = progress(&organization).log;

    quit(&organization.member.organizations);
    host.then(opens(2, exactly(page(&[]))));
    host.then(opens(3, page_of(&organization.log[..1], true)));
    host.then(lost());
    let again = client(&organization.member, &host);
    assert!(again.follow(&organization.member.kept).is_err());

    host.then(opens(4, certified(&organization, &organization.log[1..])));
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    assert_eq!(progress(&organization).log, mark);

    quit(&organization.member.organizations);
    host.then(opens(5, certified(&organization, &organization.log[1..])));
    assert_eq!(
        client(&organization.member, &host).follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    assert_eq!(asked_after(&host).last(), Some(&1));
    assert_eq!(progress(&organization).log, mark);
}

/// A check's page that ends at the newest entry the app holds, and says the
/// host has more, is not the host's end: the reading goes on.
#[test]
fn a_check_page_that_ends_at_the_newest_entry_with_more_reads_on() {
    let mut organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    certify_people(&mut organization, 1, 9);

    quit(&organization.member.organizations);
    let mut ending = certified(&organization, &organization.log[1..2]);
    ending["document"]["with"]["more"] = serde_json::json!(true);
    host.then(opens(2, ending));
    host.then(opens(3, page(&organization.log[2..])));
    assert_eq!(
        client(&organization.member, &host).follow(&organization.member.kept),
        Ok(Reading::Read { head: 3 })
    );
    assert_eq!(asked_after(&host), [0, 1, 2]);
}

/// A certificate in the right name that its person's key did not sign is
/// not taken, and the real one is asked for at the next start.
#[test]
fn a_certificate_its_person_did_not_sign_is_not_taken() {
    let organization = Organization::new();
    let joined = organization.member.kept.joined();
    let theo = certificate(
        &organization,
        &organization.member.keys,
        joined.principal.clone(),
        joined.device.as_str(),
    );
    // Ada's name, Theo's signature.
    let forged = certificate(
        &organization,
        &organization.member.keys,
        principal(OWNER),
        "mdev-ada1",
    );
    let mut served = page(&organization.log);
    served["document"]["with"]["entries"][0]["device"] = serde_json::to_value(&forged).unwrap();
    served["document"]["with"]["entries"][1]["device"] = serde_json::to_value(&theo).unwrap();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, served.clone())],
    );
    let first = client(&organization.member, &host);
    first.follow(&organization.member.kept).unwrap();
    let whose = |client: &super::super::client::DeviceClient| {
        let devices = client.devices(&organization.member.kept).unwrap();
        devices
            .iter()
            .map(|device| device.statement.principal.as_str().to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(whose(&first), ["prn-theo"]);

    // The same again: Ada still lacks one. Then the real one.
    for (step, served) in [
        (2, served),
        (3, certified(&organization, &organization.log)),
    ] {
        quit(&organization.member.organizations);
        host.then(opens(step, served));
        let again = client(&organization.member, &host);
        again.follow(&organization.member.kept).unwrap();
        let expected: &[&str] = match step {
            2 => &["prn-theo"],
            _ => &["prn-theo", OWNER],
        };
        assert_eq!(whose(&again), expected);
    }
    assert_eq!(asked_after(&host), [0, 0, 0]);
}

/// While the host is behind, every reading checks again; the certificates
/// a page lacked are asked for in the first of them only.
#[test]
fn missing_certificates_are_asked_for_once_in_a_process() {
    let mut organization = Organization::new();
    certify_people(&mut organization, 2, 9);
    // Ada's certificate only: Theo's is missing.
    let mut served = page(&organization.log);
    let ada = certificate(
        &organization,
        &organization.owner.1,
        principal(OWNER),
        "mdev-ada1",
    );
    served["document"]["with"]["entries"][0]["device"] = serde_json::to_value(&ada).unwrap();
    let host = TestHost::new(&organization.member.organizations, [opens(1, served)]);
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();

    // The host went back to entry 3, and keeps lacking entry 4.
    quit(&organization.member.organizations);
    let three = &organization.log[..3];
    host.then(opens(2, page(&three[1..])));
    host.then(opens(3, page(three)));
    host.then(opens(4, page(&three[2..])));
    let again = client(&organization.member, &host);
    for _ in 0..2 {
        assert_eq!(
            again.follow(&organization.member.kept),
            Ok(Reading::Broken {
                head: 3,
                why: Why::Behind
            })
        );
    }
    assert_eq!(asked_after(&host), [0, 1, 0, 2]);
}

/// A host behind whose log ends in an entry that does not hold: behind is
/// what the reading says, so the window is told.
#[test]
fn a_host_behind_whose_log_ends_in_an_entry_that_does_not_hold_is_behind() {
    let mut organization = Organization::new();
    let two = organization.head();
    certify_people(&mut organization, 1, 9);
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();

    // Another entry 3, in Ada's name and with Theo's signature.
    let bad = organization.signed_by(
        &organization.member.keys,
        organization.theo(),
        two,
        Change::Member {
            by: principal(OWNER),
            member: dure_team::identity::Member {
                principal: principal("prn-zed"),
                person_key: *organization.owner.1.device(),
                role: dure_team::id::RoleName::new("organization.member").unwrap(),
                handle: dure_team::id::Handle::new("zed").unwrap(),
                display_name: "zed".into(),
            },
        },
    );
    let theirs = [
        organization.log[0].clone(),
        organization.log[1].clone(),
        bad,
    ];
    quit(&organization.member.organizations);
    host.then(opens(2, page(&theirs[2..])));
    host.then(opens(3, certified(&organization, &theirs)));
    assert_eq!(
        client(&organization.member, &host).follow(&organization.member.kept),
        Ok(Reading::Broken {
            head: 2,
            why: Why::Behind
        })
    );
}

/// A `revoked` as the first answer after a start shows nothing of the host's
/// log: the check is not done, and the log is read from the first entry.
#[test]
fn a_revoked_first_answer_after_a_start_is_no_check() {
    let mut organization = Organization::new();
    let xena = PublicKey::from_bytes([9; 32]).unwrap();
    organization.certify("prn-xena", xena, "organization.member", "xena");
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();

    // Xena's removal, after the app's newest entry, as the refusal's proof.
    let removal = organization.next(organization.removal_of("prn-xena", xena));
    quit(&organization.member.organizations);
    host.then(refused(2, exactly(revoked(removal, Vec::new()))));
    host.then(opens(3, certified(&organization, &organization.log[..2])));
    assert_eq!(
        client(&organization.member, &host).follow(&organization.member.kept),
        Ok(Reading::Broken {
            head: 2,
            why: Why::Behind
        })
    );
    assert_eq!(asked_after(&host), [0, 2, 0]);
}

/// This device's person was removed while the app was closed. The refusal
/// first brings entries the app holds, up to its newest, with more to come:
/// the reading goes on to the removal, and the app is removed. It was before
/// this check too, by reading the host's log from its first entry; this pins
/// that a refusal's page served again goes on.
#[test]
fn a_removal_whose_refusal_first_brings_only_entries_held_is_found() {
    use super::super::test_host::THEO;
    let mut organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    certify_people(&mut organization, 1, 9);
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));

    quit(&organization.member.organizations);
    let log = &organization.log;
    host.then(refused(2, revoked(removal.clone(), log[..2].to_vec())));
    host.then(refused(3, revoked(removal.clone(), log[2..].to_vec())));
    host.then(refused(4, revoked(removal, Vec::new())));
    assert_eq!(
        client(&organization.member, &host).follow(&organization.member.kept),
        Ok(Reading::Removed)
    );
    assert!(organization
        .member
        .organizations
        .find(organization.id())
        .unwrap()
        .is_none());
    // Nothing lies between the last entry it brought and the removal: it is
    // not asked for more.
    assert_eq!(asked_after(&host), [0, 0, 2]);
}

/// The first reading after a start fails, as when the app starts offline:
/// the certificates a page lacked are still asked for by the next check.
#[test]
fn certificates_are_asked_for_by_the_first_check_that_comes_back() {
    let mut organization = Organization::new();
    certify_people(&mut organization, 1, 9);
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();

    quit(&organization.member.organizations);
    host.then(lost());
    let again = client(&organization.member, &host);
    assert!(again.follow(&organization.member.kept).is_err());
    host.then(opens(2, certified(&organization, &organization.log)));
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Read { head: 3 })
    );
    assert_eq!(again.devices(&organization.member.kept).unwrap().len(), 2);
    assert_eq!(asked_after(&host)[1..], [0, 0]);
}

/// While the host is behind, its log read from the first entry takes the
/// place of the app's in memory: the certificates the app holds stay, and
/// one served again is not kept twice.
#[test]
fn a_host_s_log_read_while_it_is_behind_keeps_the_certificates_held() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();

    quit(&organization.member.organizations);
    host.then(opens(2, exactly(page(&[]))));
    host.then(opens(3, certified(&organization, &organization.log[..1])));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Broken {
            head: 1,
            why: Why::Behind
        })
    );
    let devices = again.devices(&organization.member.kept).unwrap();
    let whose: Vec<_> = devices
        .iter()
        .map(|device| device.statement.principal.as_str())
        .collect();
    assert_eq!(whose, [OWNER, "prn-theo"]);
}

/// A refusal asked from the first entry that shows nothing of the host's log
/// leaves the check undone, and is asked again: its proof is judged, never
/// dropped with a page reused.
#[test]
fn a_refusal_that_shows_nothing_is_asked_again_for_its_proof() {
    use super::super::test_host::THEO;
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));

    quit(&organization.member.organizations);
    for uses in 2..5 {
        host.then(refused(uses, exactly(revoked(removal.clone(), Vec::new()))));
    }
    // The proof follows no log the host shows: it removes nobody, and the
    // host shows another membership.
    assert_eq!(
        client(&organization.member, &host).follow(&organization.member.kept),
        Ok(Reading::Conflict { head: 0 })
    );
    assert!(organization
        .member
        .organizations
        .find(organization.id())
        .unwrap()
        .is_some());
    assert_eq!(asked_after(&host), [0, 0, 0, 0]);
}

/// While the host was behind, the app went by its shorter log. Once the host
/// has its entries again, they are read again with their certificates: the
/// app keeps each once, also after a start (K2's trial).
#[test]
fn certificates_come_once_when_a_host_behind_has_its_entries_again() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();

    for start in 0..2_u64 {
        let uses = 2 + 3 * start;
        quit(&organization.member.organizations);
        host.then(opens(uses, exactly(page(&[]))));
        host.then(opens(
            uses + 1,
            certified(&organization, &organization.log[..1]),
        ));
        let again = client(&organization.member, &host);
        assert_eq!(
            again.follow(&organization.member.kept),
            Ok(Reading::Broken {
                head: 1,
                why: Why::Behind
            })
        );
        host.then(opens(uses + 2, certified(&organization, &organization.log)));
        assert_eq!(
            again.follow(&organization.member.kept),
            Ok(Reading::Read { head: 2 })
        );
        let devices = again.devices(&organization.member.kept).unwrap();
        assert_eq!(devices.len(), 2, "start {start}");
    }
    quit(&organization.member.organizations);
    host.then(opens(8, certified(&organization, &organization.log[1..])));
    let plain = client(&organization.member, &host);
    plain.follow(&organization.member.kept).unwrap();
    assert_eq!(plain.devices(&organization.member.kept).unwrap().len(), 2);
}

/// The host went another way and the app followed it; then the first copy
/// is back while the app is open. Every reading checks the newest entry, so
/// the next one finds it, and the app follows the first copy again (K2's
/// trial).
#[test]
fn a_host_that_went_another_way_and_came_back_is_read_through() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, certified(&organization, &organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();

    quit(&organization.member.organizations);
    let other = [organization.log[0].clone(), another_second(&organization)];
    host.then(opens(2, page(&other[1..])));
    host.then(opens(3, certified(&organization, &other)));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );

    host.then(opens(4, page(&organization.log[1..])));
    host.then(opens(5, certified(&organization, &organization.log)));
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    let hash = organization.log[1].hash(organization.id()).unwrap();
    assert_eq!(progress(&organization).head, LogHead { seq: 2, hash });
    assert_eq!(asked_after(&host), [0, 1, 0, 1, 0]);
}
