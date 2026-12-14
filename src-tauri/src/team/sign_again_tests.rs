//! Signing again the person's own changes a host that went back lost
//! (`sign_again.rs`, PR 4 of #1402), on a host that answers from a log.

use dure_team::identity::{Change, Departed, LogEntry, Member, PublicKey};

use super::super::client::{quit, DeviceClient};
use super::super::log_host::{Asked, LogHost};
use super::super::membership::Reading;
use super::super::pending::fresh_client_id;
use super::super::test_host::{principal, Organization, THEO};
use super::SignedAgain;

fn on(organization: &Organization, host: &LogHost) -> DeviceClient {
    DeviceClient::with_calls(
        organization.member.organizations.clone(),
        Box::new(host.clone()),
    )
}

/// The next entry after `log`'s newest, signed by Theo, this device's person.
fn by_theo(organization: &Organization, log: &[LogEntry], change: Change) -> LogEntry {
    let newest = log.last().unwrap();
    let head = dure_team::identity::LogHead {
        seq: newest.statement.seq,
        hash: newest.hash(organization.id()).unwrap(),
    };
    organization.signed_by(
        &organization.member.keys,
        *organization.member.keys.person(),
        head,
        change,
    )
}

fn someone(id: &str, handle: &str, key: u8) -> Member {
    Member {
        principal: principal(id),
        person_key: PublicKey::from_bytes([key; 32]).unwrap(),
        role: dure_team::id::RoleName::new("organization.member").unwrap(),
        handle: dure_team::id::Handle::new(handle).unwrap(),
        display_name: handle.to_uppercase(),
    }
}

/// Theo, an owner, admitted Zed and removed Quinn; the host was restored to
/// a copy where Ada admitted Yan instead. Returns the organization, the host
/// and Theo's app, which follows the host's history now.
fn theo_s_changes_set_aside() -> (Organization, LogHost, DeviceClient) {
    let mut organization = Organization::with_theo_as("organization.owner");
    let quinn = someone("prn-quinn", "quinn", 61);
    organization.certify(
        "prn-quinn",
        quinn.person_key,
        "organization.member",
        "quinn",
    );
    let common = organization.log.clone();
    let zed = someone("prn-zed", "zed", 62);
    let admitted = by_theo(
        &organization,
        &common,
        Change::Member {
            by: principal(THEO),
            member: zed,
        },
    );
    let mut ours = [common.clone(), vec![admitted]].concat();
    let removed = by_theo(
        &organization,
        &ours,
        Change::Removal {
            by: principal(THEO),
            departed: Departed {
                principal: principal("prn-quinn"),
                person_key: quinn.person_key,
                at_ms: 1,
            },
        },
    );
    ours.push(removed);
    organization.log = ours.clone();
    let kept = organization.member.kept.clone();
    let host = LogHost::new(organization.id(), &ours, 50);
    assert!(matches!(
        on(&organization, &host).follow(&kept),
        Ok(Reading::Read { .. })
    ));
    // Restored from a copy where Ada admitted Yan after the common entries.
    let yan = organization.signed_by(
        &organization.owner.1,
        *organization.owner.1.person(),
        dure_team::identity::LogHead {
            seq: common.last().unwrap().statement.seq,
            hash: common.last().unwrap().hash(organization.id()).unwrap(),
        },
        Change::Member {
            by: principal(super::super::test_host::OWNER),
            member: someone("prn-yan", "yan", 63),
        },
    );
    let theirs = [common, vec![yan]].concat();
    host.put_back(&theirs);
    quit(&organization.member.organizations);
    let app = on(&organization, &host);
    assert!(matches!(app.follow(&kept), Ok(Reading::Read { .. })));
    (organization, host, app)
}

fn fresh() -> impl FnMut() -> Result<dure_team::id::ClientId, super::super::client::Failed> {
    || fresh_client_id().map_err(super::super::client::Failed::from)
}

/// The person's own changes go back to the host as new entries of its log,
/// the removal first, each once; signing again then finds nothing left.
#[test]
fn an_owner_signs_their_own_changes_again_on_the_history_the_host_took() {
    let (organization, host, app) = theo_s_changes_set_aside();
    let kept = &organization.member.kept;
    let before = host.log().len();
    let _ = host.changes();
    assert_eq!(
        app.sign_again(kept, &mut fresh()),
        Ok(SignedAgain::Done { signed: 2 })
    );
    let log = host.log();
    assert_eq!(log.len(), before + 2);
    let signed: Vec<_> = log[before..]
        .iter()
        .map(|entry| match &entry.statement.change {
            Change::Removal { departed, .. } => format!("remove {}", departed.principal.as_str()),
            Change::Member { member, .. } => format!("admit {}", member.principal.as_str()),
            other => format!("{other:?}"),
        })
        .collect();
    assert_eq!(signed, ["remove prn-quinn", "admit prn-zed"]);
    assert_eq!(
        host.changes(),
        [
            Asked::Extend(before as u64 + 1),
            Asked::Extend(before as u64 + 2)
        ]
    );
    assert_eq!(
        app.sign_again(kept, &mut fresh()),
        Ok(SignedAgain::Done { signed: 0 })
    );
    assert!(host.changes().is_empty());
}
