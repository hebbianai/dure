use dure_team::id::{Handle, RoleName};
use dure_team::identity::{Change, LogHead, Member as Certified, Seen, Signed};
use serde_json::json;

use super::super::client::quit;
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
    // The device's key signs nothing any more.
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

#[test]
fn a_removed_device_reads_the_log_as_far_as_its_removal() {
    let mut organization = Organization::new();
    // While the device was away, the owner let someone in and then removed
    // the device's person.
    organization.certify(
        "prn-mina",
        *organization.owner.1.device(),
        "organization.member",
        "mina",
    );
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));
    let entries = vec![organization.log[2].clone(), removal.clone()];
    let host = TestHost::new(
        &organization.member.organizations,
        [
            opens(1, page(&organization.log[..2])),
            refused(2, revoked(removal, entries)),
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
        Ok(Reading::Read { head: 3 })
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
