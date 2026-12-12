//! The membership log kept beside the record (`kept_log.rs`): what a save
//! writes, where a reading starts after a restart, and a host that went back.

use dure_team::identity::{Change, LogHead};

use super::super::chained::Body;
use super::super::client::quit;
use super::super::membership::{Reading, Why};
use super::super::record::tests::stopping_at;
use super::super::test_host::{
    client, opens, page, page_of, principal, Organization, TestHost, OWNER,
};
use super::KeptLog;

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
        [opens(1, page(&organization.log))],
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
    // The host went back to before entry 2: its page past 1 is empty.
    host.then(opens(2, page(&[])));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Broken {
            head: 2,
            why: Why::Behind
        })
    );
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
    host.then(opens(2, page(&[another_second(&organization)])));
    let again = client(&organization.member, &host);
    assert!(matches!(
        again.follow(&organization.member.kept),
        Ok(Reading::Broken { head: 2, .. })
    ));
    assert_eq!(progress(&organization).head, organization.head());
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
    client.forget(&organization.member.kept).unwrap();
    for file in log_files(&organization) {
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
/// 1,000 people, at the 7,000 or so that what an app has seen holds
/// (`membership.rs`, `SEEN_BUDGET`), and near the log's own bound. Run by
/// hand: `cargo test -p dure --lib team::kept_log::tests::start_up_cost --
/// --ignored --nocapture`, with `--release` for what a release build costs.
#[test]
#[ignore = "a measurement, run by hand"]
fn start_up_cost() {
    use dure_team::identity::{Membership, MembershipLog, PublicKey, Seen};
    use ring::signature::KeyPair as _;
    use std::time::Instant;

    for people in [1_000_u64, 7_000, 33_000] {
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
    assert_eq!(asked_after(&host), [0, 2, head]);
}
