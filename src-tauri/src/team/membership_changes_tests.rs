use dure_team::identity::{InvalidEntry, NoAuthority};
use serde_json::{json, Value};

use super::super::management::NotManaged;
use super::super::test_host::*;
use super::*;

fn client_id() -> ClientId {
    ClientId::new("dc-membership").unwrap()
}

/// What each call sent the host: a read's `read`, or a command's `do`.
fn sent(host: &TestHost) -> Vec<Value> {
    host.seen()
        .iter()
        .map(|seen| {
            let frame: Value = serde_json::from_slice(&seen.frames[0]).unwrap();
            frame["document"].clone()
        })
        .collect()
}

/// Theo's device, a member, having read the log once; the next reading of
/// it finds nothing new.
fn ready(organization: &Organization) -> (TestHost, DeviceClient) {
    let (host, client) = following(organization);
    host.seen();
    host.then(opens(2, page(&[])));
    (host, client)
}

fn kept_now(client: &DeviceClient, organization: &Organization) -> Option<Kept> {
    client.organizations.find(organization.id()).unwrap()
}

#[test]
fn a_member_leaves_on_the_log_read_just_before_and_forgets_the_organization_here() {
    let organization = Organization::new();
    let (host, client) = ready(&organization);
    host.then(opens(
        3,
        json!({ "frame": "reply", "document": { "reply": "done" } }),
    ));
    let replied = client
        .leave(&organization.member.kept, 7, &client_id())
        .unwrap();
    assert_eq!(replied.document, Reply::Done);
    let sent = sent(&host);
    assert_eq!(sent[0]["read"], "members");
    assert_eq!(sent[1]["do"], "leave_organization");
    // Gone as a removal goes: the record, and the log this app followed.
    assert!(kept_now(&client, &organization).is_none());
    assert!(!client
        .home
        .logs
        .lock()
        .unwrap()
        .contains_key(organization.id().as_str()));
}

#[test]
fn a_leave_the_host_refuses_keeps_the_organization_here() {
    let organization = Organization::new();
    let (host, client) = ready(&organization);
    host.then(refused(3, json!({ "refused": "not_allowed" })));
    client
        .leave(&organization.member.kept, 7, &client_id())
        .unwrap_err();
    assert_eq!(sent(&host)[1]["do"], "leave_organization");
    assert!(kept_now(&client, &organization).is_some());
}

#[test]
fn a_member_who_is_not_an_owner_removes_nobody_and_sends_nothing() {
    let organization = Organization::new();
    let (host, client) = ready(&organization);
    let failed = client
        .remove_member(&organization.member.kept, principal(OWNER), 7, &client_id())
        .unwrap_err();
    assert!(
        matches!(
            failed.error,
            ClientError::Management(NotManaged::Log(InvalidEntry::NoAuthority(
                NoAuthority::NotAnOwner
            )))
        ),
        "{:?}",
        failed.error
    );
    // The log was read on, and nothing was asked of the host after it.
    let sent = sent(&host);
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["read"], "members");
}

#[test]
fn a_device_the_log_removed_signs_no_change() {
    let organization = Organization::new();
    let removal = organization.next(organization.removal_of(THEO, organization.theo()));
    let (host, client) = following(&organization);
    host.seen();
    host.then(opens(2, page(&[removal])));
    let failed = client
        .leave(&organization.member.kept, 7, &client_id())
        .unwrap_err();
    assert!(
        matches!(failed.error, ClientError::Removed),
        "{:?}",
        failed.error
    );
    // The log was read on, and nothing was asked of the host after it.
    assert_eq!(sent(&host).len(), 1);
}
