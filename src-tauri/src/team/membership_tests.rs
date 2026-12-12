use dure_team::id::{Handle, RoleName};
use dure_team::identity::{
    Change, LogHead, Member as Certified, MembershipLog, PublicKey, Seen, Signed,
};
use serde_json::json;

use super::super::client::quit;
use super::super::keys::OrganizationKeys;
use super::super::keystore::test_file_store;
use super::super::test_host::*;
use super::*;

/// What the record of the organization holds now, if it is there.
fn kept(organization: &Organization) -> Option<Kept> {
    organization
        .member
        .organizations
        .find(organization.id())
        .unwrap()
}

/// Where each `members` query asked to go on from.
fn asked_after(host: &TestHost) -> Vec<u64> {
    host.seen()
        .iter()
        .map(|seen| {
            let frame: dure_team::frame::ToHost<Query> =
                serde_json::from_slice(&seen.frames[0]).unwrap();
            match frame {
                dure_team::frame::ToHost::Query {
                    document: Query::Members { after, .. },
                    requires,
                } => {
                    assert_eq!(requires, ["members.v1"]);
                    after
                }
                other => panic!("not a members query: {other:?}"),
            }
        })
        .collect()
}

#[test]
fn the_log_is_read_and_what_was_seen_is_kept() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    let client = client(&organization.member, &host);

    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    assert_eq!(asked_after(&host), [0]);
    let seen = kept(&organization).unwrap().joined().progress.seen.clone();
    assert_ne!(seen, Seen::default());

    // The next reading goes on from where the log ends.
    host.then(opens(2, page(&[])));
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    assert_eq!(asked_after(&host), [2]);

    // After a restart the log is read again from its first entry, with what
    // was seen.
    quit(&organization.member.organizations);
    host.then(opens(4, page(&organization.log)));
    let again = super::super::test_host::client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    assert_eq!(kept(&organization).unwrap().joined().progress.seen, seen);
}

#[test]
fn a_removal_in_the_log_drops_the_keys_and_the_record() {
    let mut organization = Organization::new();
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));
    organization.log.push(removal);
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );

    assert_eq!(
        client(&organization.member, &host).follow(&organization.member.kept),
        Ok(Reading::Removed)
    );
    assert_eq!(kept(&organization), None);
    assert_keys_dropped(&organization);
}

/// The device's key signs nothing any more.
fn assert_keys_dropped(organization: &Organization) {
    let session = dure_team::identity::Session {
        organization: organization.id().clone(),
        host: dure_team::identity::HostFingerprint::new([7; 32]),
        exported: [1; 32],
    };
    let opener =
        dure_team::identity::Opener::Device(organization.member.kept.joined().device.clone());
    assert!(dure_team::identity::Credential::sign(
        opener,
        &session,
        &organization.member.keys,
        organization.member.keys.device()
    )
    .is_err());
}

#[test]
fn a_revoked_whose_proof_holds_by_the_log_drops_the_keys_and_the_record() {
    let organization = Organization::new();
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));
    let host = TestHost::new(
        &organization.member.organizations,
        [
            opens(1, page(&organization.log)),
            // The proof alone, beyond the log the device follows.
            refused(2, revoked(removal, Vec::new())),
        ],
    );
    let client = client(&organization.member, &host);
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );

    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Removed)
    );
    assert_eq!(kept(&organization), None);
}

/// Someone `organization`'s owner made an owner too, whose person key is
/// the owner's device key, so the owner's keys sign for her.
fn mina(organization: &mut Organization) -> PublicKey {
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.owner", "mina");
    mina
}

/// The removal of Theo, as Mina signs it.
fn removed_by_mina(organization: &Organization, mina: PublicKey) -> LogEntry {
    organization.signed_by(
        &organization.owner.1,
        mina,
        organization.head(),
        Change::Removal {
            by: principal("prn-mina"),
            departed: dure_team::identity::Departed {
                principal: principal(THEO),
                person_key: organization.theo(),
                at_ms: 1,
            },
        },
    )
}

#[test]
fn a_removed_device_reads_the_log_as_far_as_its_removal() {
    let mut organization = Organization::new();
    let read = organization.log.clone();
    // While the device was away, Mina became an owner and removed Theo: only
    // the entries the refusal carries show that she may.
    let mina = mina(&mut organization);
    let removal = removed_by_mina(&organization, mina);
    let entries = vec![organization.log[2].clone(), removal.clone()];
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&read)), refused(2, revoked(removal, entries))],
    );
    let client = client(&organization.member, &host);
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Removed)
    );
    assert_eq!(kept(&organization), None);
}

#[test]
fn a_removed_device_asks_again_while_the_proof_lies_beyond_the_entries() {
    let mut organization = Organization::new();
    let read = organization.log.clone();
    let mina = mina(&mut organization);
    let certificate = organization.log[2].clone();
    let removal = removed_by_mina(&organization, mina);
    let host = TestHost::new(
        &organization.member.organizations,
        [
            opens(1, page(&read)),
            // The entries stop before the proof: the device asks again.
            refused(2, revoked(removal.clone(), vec![certificate])),
            refused(3, revoked(removal.clone(), vec![removal])),
        ],
    );
    let client = client(&organization.member, &host);
    client.follow(&organization.member.kept).unwrap();
    host.seen();
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Removed)
    );
    assert_eq!(asked_after(&host), [2, 3]);
}

#[test]
fn the_log_is_read_page_by_page() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [
            opens(1, page_of(&organization.log[..1], true)),
            opens(2, page(&organization.log[1..])),
        ],
    );
    assert_eq!(
        client(&organization.member, &host).follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    assert_eq!(asked_after(&host), [0, 1]);
}

#[test]
fn entries_of_a_revoked_that_do_not_hold_decide_nothing() {
    let organization = Organization::new();
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));
    // An entry that does not hold where the removal would follow.
    let forged = organization.signed_by(
        &organization.member.keys,
        organization.theo(),
        organization.head(),
        organization.removal_of(THEO, organization.theo()),
    );
    let mut wrong_history = organization.head();
    wrong_history.hash = removal.hash(organization.id()).unwrap();
    let elsewhere = organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        wrong_history,
        organization.removal_of(THEO, organization.theo()),
    );
    let host = TestHost::new(
        &organization.member.organizations,
        [
            opens(1, page(&organization.log)),
            refused(2, revoked(removal, vec![forged])),
            // The next entry, naming another entry before it.
            refused(3, revoked(elsewhere, Vec::new())),
            // It does not fit, so the log is read from its first entry: no
            // removal there.
            opens(4, page(&organization.log)),
        ],
    );
    let client = client(&organization.member, &host);
    client.follow(&organization.member.kept).unwrap();

    let reading = client.follow(&organization.member.kept);
    assert!(
        matches!(reading, Ok(Reading::Broken { head: 2, .. })),
        "{reading:?}"
    );
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Conflict { head: 2 })
    );
    assert!(kept(&organization).is_some());
}

#[test]
fn an_owner_the_app_saw_go_removes_nobody_after_a_host_went_back() {
    let mut organization = Organization::new();
    let (_bob_home, bob_store) = test_file_store();
    let bob = OrganizationKeys::generate(&bob_store).unwrap();
    organization.certify("prn-bob", *bob.person(), "organization.owner", "bob");
    let before_his_removal = organization.log.clone();
    let removal = organization.next(organization.removal_of("prn-bob", *bob.person()));
    organization.log.push(removal);
    // Bob, removed, signs Theo's removal on the log the host goes back to.
    let by_bob = organization.signed_by(
        &bob,
        *bob.person(),
        LogHead {
            seq: 3,
            hash: before_his_removal[2].hash(organization.id()).unwrap(),
        },
        Change::Removal {
            by: principal("prn-bob"),
            departed: dure_team::identity::Departed {
                principal: principal(THEO),
                person_key: organization.theo(),
                at_ms: 1,
            },
        },
    );
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    client(&organization.member, &host)
        .follow(&organization.member.kept)
        .unwrap();

    // The app starts again; the host went back, and sends Bob's removal.
    quit(&organization.member.organizations);
    host.then(opens(2, page(&before_his_removal)));
    let by_bob_again = by_bob.clone();
    host.then(refused(3, revoked(by_bob.clone(), Vec::new())));
    // Its proof follows no entry of the app's log, which holds Bob's
    // removal: the host's log, read from its first entry, decides.
    let mut went_back = before_his_removal.clone();
    went_back.push(by_bob);
    host.then(opens(4, page(&went_back)));
    let again = client(&organization.member, &host);
    // Not the log's end: the app followed more than the host now serves.
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Broken {
            head: 4,
            why: Why::Behind
        })
    );
    // There Bob, whom the app saw go, removes nobody: the host shows
    // another membership.
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Conflict { head: 4 })
    );
    assert!(kept(&organization).is_some());

    // With the kept log's files gone, the app reads from the host's first
    // entry: the proof follows that log, and its signer, whom the app saw
    // go, removes nobody.
    quit(&organization.member.organizations);
    let directory = organization.member.organizations.directory().to_owned();
    for ending in ["log", "log-journal"] {
        let id = organization.member.kept.id();
        let _ = std::fs::remove_file(directory.join(format!("{id}.{ending}")));
    }
    host.then(opens(5, page(&before_his_removal)));
    host.then(refused(6, revoked(by_bob_again, Vec::new())));
    let fresh = client(&organization.member, &host);
    for _ in 0..2 {
        assert_eq!(
            fresh.follow(&organization.member.kept),
            Ok(Reading::Broken {
                head: 3,
                why: Why::Behind
            })
        );
    }
    assert!(kept(&organization).is_some());
}

/// The hostile-host cases of D0 (H3, Q1) that a reading of the log meets:
/// each keeps the organization, its keys and its record.
#[test]
fn a_forged_member_ends_the_log_before_it() {
    let organization = Organization::new();
    // Said to be the owner's, and signed with Theo's key.
    let forged = organization.signed_by(
        &organization.member.keys,
        organization.theo(),
        organization.head(),
        Change::Member {
            by: principal(OWNER),
            member: Certified {
                principal: principal("prn-eve"),
                person_key: *organization.owner.1.device(),
                role: RoleName::new("organization.owner").unwrap(),
                handle: Handle::new("eve").unwrap(),
                display_name: "eve".into(),
            },
        },
    );
    let mut served = organization.log.clone();
    served.push(forged);
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&served))],
    );

    let reading = client(&organization.member, &host).follow(&organization.member.kept);
    assert!(
        matches!(reading, Ok(Reading::Broken { head: 2, .. })),
        "{reading:?}"
    );
    assert!(kept(&organization).is_some());
}

#[test]
fn someone_a_member_lets_in_is_not_in() {
    let organization = Organization::new();
    // Theo signs it as himself, and is no owner.
    let by_a_member = organization.signed_by(
        &organization.member.keys,
        organization.theo(),
        organization.head(),
        Change::Member {
            by: principal(THEO),
            member: Certified {
                principal: principal("prn-eve"),
                person_key: *organization.owner.1.device(),
                role: RoleName::new("organization.owner").unwrap(),
                handle: Handle::new("eve").unwrap(),
                display_name: "eve".into(),
            },
        },
    );
    let mut served = organization.log.clone();
    served.push(by_a_member);
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&served))],
    );
    let client = client(&organization.member, &host);

    // The entry holds and takes no effect: the log passes over it.
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head: 3 })
    );
    let followed = client.followed(&organization.member.kept).unwrap();
    let followed = lock(&followed);
    let keys = &organization.member.keys;
    let trust = Trust {
        organization: organization.id(),
        root_key: &organization.member.kept.joined().root_key,
        log: &followed.log,
        keys,
    };
    assert!(!trust.is_in(&principal("prn-eve")));
    assert!(trust.is_in(&principal(THEO)));
}

#[test]
fn a_later_entry_without_the_earlier_ones_is_not_taken() {
    let organization = Organization::new();
    let gap = LogHead {
        seq: organization.head().seq + 1,
        ..organization.head()
    };
    let ahead = organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        gap,
        organization.removal_of(THEO, organization.theo()),
    );
    let mut served = organization.log.clone();
    served.push(ahead);
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&served))],
    );

    let reading = client(&organization.member, &host).follow(&organization.member.kept);
    assert!(
        matches!(reading, Ok(Reading::Broken { head: 2, .. })),
        "{reading:?}"
    );
    assert!(kept(&organization).is_some());
}

#[test]
fn a_revoked_without_a_proof_that_holds_keeps_everything() {
    let organization = Organization::new();
    // A removal that Theo's own key signed, as if by the owner.
    let self_signed = organization.signed_by(
        &organization.member.keys,
        organization.theo(),
        organization.head(),
        organization.removal_of(THEO, organization.theo()),
    );
    // A removal of someone else whom the host gave the same id.
    let other_person =
        organization.next(organization.removal_of(THEO, *organization.owner.1.device()));
    let host = TestHost::new(
        &organization.member.organizations,
        [
            opens(1, page(&organization.log)),
            refused(2, revoked(self_signed, Vec::new())),
            refused(3, revoked(other_person, Vec::new())),
            refused(
                4,
                json!({ "frame": "refused", "document": { "refused": "frozen" } }),
            ),
        ],
    );
    let client = client(&organization.member, &host);
    assert!(client.follow(&organization.member.kept).is_ok());

    for _ in 0..2 {
        assert_eq!(
            client.follow(&organization.member.kept),
            Ok(Reading::Read { head: 2 })
        );
    }
    assert!(matches!(
        client.follow(&organization.member.kept),
        Err(Failed {
            error: ClientError::Refused(_),
            ..
        })
    ));
    assert!(kept(&organization).is_some());
}

#[test]
fn hello_answers_the_hosts_word_on_the_organization() {
    let organization = Organization::new();
    let hello = json!({
        "answer": "hello",
        "with": {
            "organization": { "id": organization.id().as_str(), "name": "Harbor" },
            "host": { "serverId": "server-1", "relay": "relay.example:443" },
            "you": { "principal": THEO, "device": "mdev-theo1", "standing": "active" },
            "log": 2,
            "features": ["members.v1", "watch.v1"],
        },
    });
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, json!({ "frame": "answer", "document": hello }))],
    );
    let answered = client(&organization.member, &host)
        .hello(&organization.member.kept)
        .unwrap();
    assert_eq!(answered.document.organization.name, "Harbor");
    assert_eq!(answered.document.log, 2);
}

#[test]
fn someone_seen_gone_stays_gone_after_a_host_goes_back() {
    let mut organization = Organization::new();
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    let before_removal = organization.log.clone();
    let removal = organization.next(organization.removal_of("prn-mina", mina));
    organization.log.push(removal);
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    assert_eq!(
        client(&organization.member, &host).follow(&organization.member.kept),
        Ok(Reading::Read { head: 4 })
    );

    // The app starts again, and the host went back to before the removal.
    quit(&organization.member.organizations);
    host.then(opens(2, page(&before_removal)));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&organization.member.kept),
        Ok(Reading::Broken {
            head: 4,
            why: Why::Behind
        })
    );
    let followed = again.followed(&organization.member.kept).unwrap();
    let followed = lock(&followed);
    let trust = Trust {
        organization: organization.id(),
        root_key: &organization.member.kept.joined().root_key,
        log: &followed.log,
        keys: &organization.member.keys,
    };
    // What the app saw stays true: she does not come back.
    assert!(!trust.is_in(&principal("prn-mina")));
}

#[test]
fn the_certificates_of_members_devices_are_kept_with_the_log() {
    let organization = Organization::new();
    let joined = organization.member.kept.joined();
    let certificate = Signed::sign(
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
    .unwrap();
    let mut answer = page(&organization.log);
    answer["document"]["with"]["entries"][1]["device"] =
        serde_json::to_value(&certificate).unwrap();
    let host = TestHost::new(&organization.member.organizations, [opens(1, answer)]);
    let client = client(&organization.member, &host);

    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head: 2 })
    );
    assert_eq!(
        client.devices(&organization.member.kept).unwrap(),
        [certificate]
    );
}

#[test]
fn what_another_program_saved_is_read_with_the_log_and_never_joined() {
    let mut organization = Organization::new();
    let (_bob_home, bob_store) = test_file_store();
    let bob = OrganizationKeys::generate(&bob_store).unwrap();
    organization.certify("prn-bob", *bob.person(), "organization.owner", "bob");
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    let client = client(&organization.member, &host);
    client.follow(&organization.member.kept).unwrap();

    // Another program over the same records saw Bob removed, and saved that.
    let removal = organization.next(organization.removal_of("prn-bob", *bob.person()));
    let mut elsewhere = MembershipLog::read_by(organization.theo(), Seen::default());
    let mut with_removal = organization.log.clone();
    with_removal.push(removal);
    elsewhere
        .extend(
            organization.id(),
            &organization.member.kept.joined().root_key,
            &organization.member.keys,
            &with_removal,
        )
        .unwrap();
    let saved_elsewhere = elsewhere.seen().clone();
    organization
        .member
        .organizations
        .update_progress(&organization.member.kept, |progress| {
            progress.seen = saved_elsewhere.clone()
        })
        .unwrap();

    // This program reads on and saves: its log is read again with that.
    host.then(opens(2, page(&[])));
    client.follow(&organization.member.kept).unwrap();
    let followed = client.followed(&organization.member.kept).unwrap();
    let followed = lock(&followed);
    let trust = Trust {
        organization: organization.id(),
        root_key: &organization.member.kept.joined().root_key,
        log: &followed.log,
        keys: &organization.member.keys,
    };
    assert!(
        !trust.is_in(&principal("prn-bob")),
        "what was saved still counts"
    );
    assert_eq!(
        kept(&organization).unwrap().joined().progress.seen,
        *followed.log.seen()
    );
}

#[test]
fn a_removal_on_the_log_a_host_went_back_to_is_found_from_its_first_entry() {
    let mut organization = Organization::new();
    let went_back_to = organization.log.clone();
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    // The host went back to before Mina, and Ada removed Theo there.
    let removal = organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        LogHead {
            seq: 2,
            hash: went_back_to[1].hash(organization.id()).unwrap(),
        },
        organization.removal_of(THEO, organization.theo()),
    );
    let mut theirs = went_back_to.clone();
    theirs.push(removal.clone());
    let host = TestHost::new(
        &organization.member.organizations,
        [
            opens(1, page(&organization.log)),
            // The proof alone: it does not fit this app's log.
            refused(2, revoked(removal.clone(), Vec::new())),
            // Read from the first entry: the host's log as far as the removal.
            refused(3, revoked(removal, theirs)),
        ],
    );
    let client = client(&organization.member, &host);
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head: 3 })
    );
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Removed)
    );
    assert_eq!(kept(&organization), None);
}

#[test]
fn a_proof_beyond_a_gap_is_none_and_the_log_from_its_first_entry_decides() {
    let mut organization = Organization::new();
    let read = organization.log.clone();
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));
    let mut theirs = organization.log.clone();
    theirs.push(removal.clone());
    let host = TestHost::new(
        &organization.member.organizations,
        [
            opens(1, page(&read)),
            // Seq 4 after this app's 2: a gap.
            refused(2, revoked(removal.clone(), Vec::new())),
            refused(3, revoked(removal.clone(), theirs)),
        ],
    );
    let client = client(&organization.member, &host);
    client.follow(&organization.member.kept).unwrap();
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Removed)
    );

    // A host whose log from its first entry has no such removal removes
    // nobody, whatever proof it sends.
    let organization = Organization::new();
    let mut away = organization.log.clone();
    let filler =
        organization.next(organization.removal_of("prn-nobody", *organization.owner.1.device()));
    away.push(filler);
    // Signed by the owner and numbered past a gap after this app's newest
    // entry: seq 4 after 2.
    let gap_proof = organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        LogHead {
            seq: 3,
            hash: away[2].hash(organization.id()).unwrap(),
        },
        organization.removal_of(THEO, organization.theo()),
    );
    assert_eq!(gap_proof.statement.seq, 4);
    let host = TestHost::new(
        &organization.member.organizations,
        [
            opens(1, page(&organization.log)),
            refused(2, revoked(gap_proof, Vec::new())),
            opens(3, page(&organization.log)),
        ],
    );
    let client = super::super::test_host::client(&organization.member, &host);
    client.follow(&organization.member.kept).unwrap();
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Conflict { head: 2 })
    );
    assert!(kept(&organization).is_some());
}

#[test]
fn entries_that_change_nothing_never_grow_what_was_seen_past_its_budget() {
    let organization = Organization::new();
    // Theo signs people in, and is no owner: each entry holds, changes
    // nothing, and is kept as seen.
    let mut served = organization.log.clone();
    for n in 0..200 {
        let (_home, store) = test_file_store();
        let key = *OrganizationKeys::generate(&store).unwrap().person();
        let head = LogHead {
            seq: served.len() as u64,
            hash: served.last().unwrap().hash(organization.id()).unwrap(),
        };
        served.push(organization.signed_by(
            &organization.member.keys,
            organization.theo(),
            head,
            Change::Member {
                by: principal(THEO),
                member: Certified {
                    principal: principal(&format!("prn-n{n}")),
                    person_key: key,
                    role: RoleName::new("organization.member").unwrap(),
                    handle: Handle::new(format!("n{n}")).unwrap(),
                    display_name: format!("n{n}"),
                },
            },
        ));
    }
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&served))],
    );

    let reading = client(&organization.member, &host).follow(&organization.member.kept);
    assert!(
        matches!(
            reading,
            Ok(Reading::Broken {
                why: Why::TooMuchSeen,
                ..
            })
        ),
        "{reading:?}"
    );
    let seen = kept(&organization).unwrap().joined().progress.seen.clone();
    assert!(serde_json::to_vec(&seen).unwrap().len() <= SEEN_BUDGET + MOST_SEEN_PER_ENTRY);
}

#[test]
fn a_removal_the_kept_log_shows_stays_seen_whatever_another_program_saved() {
    let mut organization = Organization::new();
    let kept_now = organization.member.kept.clone();
    let (_bob_home, bob_store) = test_file_store();
    let bob = OrganizationKeys::generate(&bob_store).unwrap();
    organization.certify("prn-bob", *bob.person(), "organization.owner", "bob");
    let before_his_removal = organization.log.clone();
    // This program saw Bob removed.
    let removal = organization.next(organization.removal_of("prn-bob", *bob.person()));
    let mut with_removal = before_his_removal.clone();
    with_removal.push(removal);
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&with_removal))],
    );
    client(&organization.member, &host)
        .follow(&kept_now)
        .unwrap();

    // It starts again, and its log begins with what it saw.
    quit(&organization.member.organizations);
    let again = client(&organization.member, &host);
    again.followed(&kept_now).unwrap();
    // Another program, which never saw Bob go, saves what it saw.
    let mut elsewhere = MembershipLog::read_by(organization.theo(), Seen::default());
    elsewhere
        .extend(
            organization.id(),
            &kept_now.joined().root_key,
            &organization.member.keys,
            &before_his_removal,
        )
        .unwrap();
    organization
        .member
        .organizations
        .update_progress(&kept_now, |progress| {
            progress.seen = elsewhere.seen().clone()
        })
        .unwrap();

    // The host went back, and Bob removed Theo there. The other program's
    // record never saw Bob go, but this app's kept log has his removal, and
    // the reading starts from it: Bob is gone, and his removal of Theo
    // removes nobody. A stop between two files never forgets a removal.
    let by_bob = organization.signed_by(
        &bob,
        *bob.person(),
        LogHead {
            seq: 3,
            hash: before_his_removal[2].hash(organization.id()).unwrap(),
        },
        Change::Removal {
            by: principal("prn-bob"),
            departed: dure_team::identity::Departed {
                principal: principal(THEO),
                person_key: organization.theo(),
                at_ms: 1,
            },
        },
    );
    let mut went_back = before_his_removal.clone();
    went_back.push(by_bob);
    host.then(opens(2, page(&went_back)));
    assert_eq!(
        again.follow(&kept_now),
        Ok(Reading::Broken {
            head: 4,
            why: Why::Behind
        })
    );
    assert!(kept(&organization).is_some());
    // Bob's removal, read again from the kept log, is what the record saw.
    let seen = kept(&organization).unwrap().joined().progress.seen.clone();
    assert!(seen.gone().any(|key| key == bob.person()));
}

/// What another program saved is read with this log, never joined with what
/// this one saw, also in the same process (D0 4.1): a removal of this device
/// that the other's reading counts drops it. This app saw Bob go beside its
/// log and passed over Bob's removal of Theo; the other program never saw
/// Bob go.
#[test]
fn a_removal_another_program_s_reading_counts_drops_the_keys_in_the_same_process() {
    let mut organization = Organization::new();
    let kept_now = organization.member.kept.clone();
    let (_bob_home, bob_store) = test_file_store();
    let bob = OrganizationKeys::generate(&bob_store).unwrap();
    organization.certify("prn-bob", *bob.person(), "organization.owner", "bob");
    let with_bob = organization.log.clone();
    let root = kept_now.joined().root_key;
    let read_as_theo = |entries: &[dure_team::identity::LogEntry]| {
        let mut log = MembershipLog::read_by(organization.theo(), Seen::default());
        log.extend(organization.id(), &root, &organization.member.keys, entries)
            .unwrap();
        log.seen().clone()
    };
    // Elsewhere Ada removed Bob, and this app saw it.
    let bob_went = organization.next(organization.removal_of("prn-bob", *bob.person()));
    let saw = read_as_theo(&[with_bob.clone(), vec![bob_went]].concat());
    organization
        .member
        .organizations
        .update_progress(&kept_now, |progress| progress.seen = saw)
        .unwrap();
    let by_bob = organization.signed_by(
        &bob,
        *bob.person(),
        organization.head(),
        Change::Removal {
            by: principal("prn-bob"),
            departed: dure_team::identity::Departed {
                principal: principal(THEO),
                person_key: organization.theo(),
                at_ms: 1,
            },
        },
    );
    let mut log = with_bob.clone();
    log.push(by_bob);
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&log)), opens(2, page(&[]))],
    );
    let client = client(&organization.member, &host);
    assert_eq!(client.follow(&kept_now), Ok(Reading::Read { head: 4 }));
    assert!(kept(&organization).is_some());
    // Another program, which never saw Bob go, saves what it saw.
    let elsewhere = read_as_theo(&with_bob);
    organization
        .member
        .organizations
        .update_progress(&kept_now, |progress| progress.seen = elsewhere)
        .unwrap();
    assert_eq!(client.follow(&kept_now), Ok(Reading::Removed));
    assert_eq!(kept(&organization), None);
    assert_keys_dropped(&organization);
}

#[test]
fn a_drop_is_sealed_when_what_was_seen_is_more_than_a_record_holds() {
    let organization = Organization::new();
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    let client = client(&organization.member, &host);
    client.follow(&organization.member.kept).unwrap();

    let mut seen =
        serde_json::to_value(&kept(&organization).unwrap().joined().progress.seen).unwrap();
    let took = seen["tookEffect"].as_array_mut().unwrap();
    for n in 0u32..70_000 {
        let mut hash = [1; 32];
        hash[..4].copy_from_slice(&n.to_be_bytes());
        took.push(serde_json::to_value(dure_team::identity::EntryHash::new(hash)).unwrap());
    }
    let seen: Seen = serde_json::from_value(seen).unwrap();
    assert!(serde_json::to_vec(&seen).unwrap().len() > 4 * 1024 * 1024);

    client
        .drop_organization(&organization.member.kept, seen)
        .unwrap();
    assert_eq!(kept(&organization), None);
    assert_keys_dropped(&organization);
}

#[test]
fn a_log_that_does_not_reach_what_the_app_followed_is_not_its_end() {
    let mut organization = Organization::new();
    let kept_now = organization.member.kept.clone();
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    assert_eq!(
        client(&organization.member, &host).follow(&kept_now),
        Ok(Reading::Read { head: 3 })
    );
    let newest = organization.head();
    assert_eq!(kept(&organization).unwrap().joined().progress.head, newest);

    // The app starts again; the host serves a shorter log, then another
    // entry where the app had Mina's.
    quit(&organization.member.organizations);
    host.then(opens(2, page(&organization.log[..2])));
    let again = client(&organization.member, &host);
    assert_eq!(
        again.follow(&kept_now),
        Ok(Reading::Broken {
            head: 3,
            why: Why::Behind
        })
    );
    // What it followed stays as it was.
    assert_eq!(kept(&organization).unwrap().joined().progress.head, newest);

    quit(&organization.member.organizations);
    let mut other = organization.log[..2].to_vec();
    other.push(organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        LogHead {
            seq: 2,
            hash: other[1].hash(organization.id()).unwrap(),
        },
        organization.removal_of("prn-nobody", *organization.owner.1.device()),
    ));
    host.then(opens(3, page(&other)));
    let again = client(&organization.member, &host);
    // The app keeps its own log, and the reading begins with its newest
    // entry: another one there is not the log's end either.
    assert_eq!(
        again.follow(&kept_now),
        Ok(Reading::Broken {
            head: 3,
            why: Why::Behind
        })
    );
    assert_eq!(kept(&organization).unwrap().joined().progress.head, newest);
}

#[test]
fn only_the_entries_a_reading_took_are_kept_once_with_their_certificates() {
    let organization = Organization::new();
    let joined = organization.member.kept.joined();
    let certificate = serde_json::to_value(
        Signed::sign(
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
    )
    .unwrap();
    // The log, then its second entry again, with a certificate.
    let mut with_repeat = organization.log.clone();
    with_repeat.push(organization.log[1].clone());
    let mut first = page(&with_repeat);
    first["document"]["with"]["entries"][2]["device"] = certificate.clone();
    // Asked from the newest, the log again from its first entry.
    let mut again = page(&organization.log);
    again["document"]["with"]["entries"][1]["device"] = certificate;
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, first), opens(2, again)],
    );
    let client = client(&organization.member, &host);

    for _ in 0..2 {
        assert_eq!(
            client.follow(&organization.member.kept),
            Ok(Reading::Read { head: 2 })
        );
    }
    assert_eq!(client.devices(&organization.member.kept).unwrap(), []);
    let followed = client.followed(&organization.member.kept).unwrap();
    assert_eq!(lock(&followed).kept.body.entries, organization.log);
}

#[test]
fn a_revoked_on_another_history_is_decided_by_the_log_from_its_first_entry() {
    let mut organization = Organization::new();
    let went_back_to = organization.log.clone();
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    // The host went back to before Mina; there Ada let two others in, then
    // removed Theo.
    let mut theirs = went_back_to.clone();
    let after = |log: &[LogEntry]| LogHead {
        seq: log.len() as u64,
        hash: log.last().unwrap().hash(organization.id()).unwrap(),
    };
    for name in ["ola", "ari"] {
        let (_home, store) = test_file_store();
        let key = *OrganizationKeys::generate(&store).unwrap().person();
        theirs.push(organization.signed_by(
            &organization.owner.1,
            *organization.owner.1.person(),
            after(&theirs),
            Change::Member {
                by: principal(OWNER),
                member: Certified {
                    principal: principal(&format!("prn-{name}")),
                    person_key: key,
                    role: RoleName::new("organization.member").unwrap(),
                    handle: Handle::new(name.to_string()).unwrap(),
                    display_name: name.into(),
                },
            },
        ));
    }
    let removal = organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        after(&theirs),
        organization.removal_of(THEO, organization.theo()),
    );
    theirs.push(removal.clone());
    let host = TestHost::new(
        &organization.member.organizations,
        [
            opens(1, page(&organization.log)),
            // Asked from 3: its entry 4, which follows another 3.
            refused(2, revoked(removal.clone(), vec![theirs[3].clone()])),
            // Read from the first entry: the host's log as far as the removal.
            refused(3, revoked(removal, theirs)),
        ],
    );
    let client = client(&organization.member, &host);
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { head: 3 })
    );
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Removed)
    );
    assert_eq!(kept(&organization), None);
}

#[test]
fn a_managed_change_is_judged_by_the_record_s_name_and_a_log_read_to_the_end() {
    let organization = Organization::new();
    let kept = &organization.member.kept;
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    let client = client(&organization.member, &host);
    // Before a reading reaches the host's end, nothing is judged.
    let failed = client.with_sealed_state(kept, |_| ()).unwrap_err();
    assert_eq!(failed.error, ClientError::Unsignable);
    assert_eq!(client.follow(kept), Ok(Reading::Read { head: 2 }));
    let (name, head) = client
        .with_sealed_state(kept, |state| (state.name.to_owned(), state.log.head()))
        .unwrap();
    assert_eq!(name, "Harbor");
    let followed = client.followed(kept).unwrap();
    assert_eq!(head, lock(&followed).log.head());
    // While a change is judged, readings go on: the log is not held.
    client
        .with_sealed_state(kept, |_| assert!(followed.try_lock().is_ok()))
        .unwrap();
    // Another program saved what it saw: nothing is judged until the log is
    // read again with it.
    organization
        .member
        .organizations
        .update_progress(kept, |progress| {
            progress.seen = dure_team::identity::Seen::default()
        })
        .unwrap();
    let failed = client.with_sealed_state(kept, |_| ()).unwrap_err();
    assert_eq!(failed.error, ClientError::Unsignable);
    host.then(opens(2, page(&[])));
    client.follow(kept).unwrap();
    client.with_sealed_state(kept, |_| ()).unwrap();
}

#[test]
fn people_come_from_the_log_read_to_its_end_and_from_nothing_before() {
    let mut organization = Organization::new();
    let mina = *organization.owner.1.device();
    organization.certify("prn-mina", mina, "organization.member", "mina");
    let removal = organization.next(organization.removal_of("prn-mina", mina));
    organization.log.push(removal);
    let kept = &organization.member.kept;
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page(&organization.log))],
    );
    let client = client(&organization.member, &host);
    // Nobody before the log is read to its end.
    assert!(client.people(kept).unwrap().is_empty());
    assert_eq!(client.follow(kept), Ok(Reading::Read { head: 4 }));
    let mut people: Vec<_> = client
        .people(kept)
        .unwrap()
        .into_iter()
        .map(|person| {
            (
                person.member.principal.as_str().to_owned(),
                person.member.role.as_str().to_owned(),
                person.gone,
            )
        })
        .collect();
    people.sort();
    assert_eq!(
        people,
        [
            (OWNER.to_owned(), "organization.owner".to_owned(), false),
            (
                "prn-mina".to_owned(),
                "organization.member".to_owned(),
                true
            ),
            (THEO.to_owned(), "organization.member".to_owned(), false),
        ]
    );
    // Another program saved what it saw: nobody until the log is read again.
    organization
        .member
        .organizations
        .update_progress(kept, |progress| progress.seen = Seen::default())
        .unwrap();
    assert!(client.people(kept).unwrap().is_empty());
}
