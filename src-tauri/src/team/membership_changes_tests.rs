use dure_team::identity::{Change, Departed, InvalidEntry, LogEntry, NoAuthority};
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

fn done() -> Value {
    json!({ "frame": "reply", "document": { "reply": "done" } })
}

/// Whether this device keeps a leave noted for the organization.
fn leaving(client: &DeviceClient, organization: &Organization) -> bool {
    client
        .organizations
        .noted(Note::Leaving, organization.member.kept.id())
}

/// Theo's own leave, as the host's log would have it next.
fn theos_leave(organization: &Organization) -> LogEntry {
    organization.signed_by(
        &organization.member.keys,
        organization.theo(),
        organization.head(),
        Change::Leave {
            departed: Departed {
                principal: principal(THEO),
                person_key: organization.theo(),
                at_ms: 7,
            },
        },
    )
}

#[test]
fn a_member_leaves_on_the_log_read_just_before_and_forgets_the_organization_here() {
    let organization = Organization::new();
    let (host, client) = ready(&organization);
    host.then(opens(3, done()));
    client
        .leave(&organization.member.kept, 7, &client_id())
        .unwrap();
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
    assert!(!leaving(&client, &organization));
}

#[test]
fn a_leave_the_host_refuses_keeps_the_organization_here() {
    let organization = Organization::new();
    let (host, client) = ready(&organization);
    host.then(refused(
        3,
        json!({ "frame": "refused", "document": { "refused": "not_allowed" } }),
    ));
    client
        .leave(&organization.member.kept, 7, &client_id())
        .unwrap_err();
    assert_eq!(sent(&host)[1]["do"], "leave_organization");
    assert!(kept_now(&client, &organization).is_some());
    // Judged and refused, it is not sent again.
    assert!(!leaving(&client, &organization));
}

/// A reply lost after the leave went: it stays noted, and asked again the
/// same bytes go, with no reading and nobody asked a second time.
#[test]
fn a_leave_whose_reply_was_lost_goes_again_as_it_went() {
    let organization = Organization::new();
    let (host, client) = ready(&organization);
    host.then(lost());
    let failed = client
        .leave(&organization.member.kept, 7, &client_id())
        .unwrap_err();
    assert!(
        matches!(failed.error, ClientError::NotSent(_)),
        "{:?}",
        failed.error
    );
    assert!(leaving(&client, &organization));
    assert!(kept_now(&client, &organization).is_some());
    let first = host.seen();

    host.then(opens(3, done()));
    client
        .leave(
            &organization.member.kept,
            8,
            &ClientId::new("dc-again").unwrap(),
        )
        .unwrap();
    let again = host.seen();
    assert_eq!(again.len(), 1);
    assert_eq!(again[0].frames, first[1].frames);
    assert!(kept_now(&client, &organization).is_none());
    assert!(!leaving(&client, &organization));
}

/// The host took the leave and its reply was lost: sent again, the host
/// says this device is out, and the log it reads shows its own leave.
#[test]
fn a_leave_the_host_took_with_its_reply_lost_ends_it_here() {
    let organization = Organization::new();
    let (host, client) = ready(&organization);
    host.then(lost());
    client
        .leave(&organization.member.kept, 7, &client_id())
        .unwrap_err();
    host.seen();

    let entry = theos_leave(&organization);
    host.then(refused(3, revoked(entry.clone(), Vec::new())));
    host.then(opens(4, page(&[entry])));
    client
        .leave(&organization.member.kept, 8, &client_id())
        .unwrap();
    assert!(kept_now(&client, &organization).is_none());
    assert!(!leaving(&client, &organization));
}

/// A note is not sealed, so another program could write one: one that
/// says the person left drops nothing, and one that can't be read goes.
#[test]
fn a_note_another_program_wrote_drops_nothing() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    host.seen();
    client
        .organizations
        .note(
            Note::Leaving,
            organization.member.kept.id(),
            br#"{"leave":"left"}"#,
        )
        .unwrap();
    client.settle_leaves();
    assert!(kept_now(&client, &organization).is_some());
    assert!(!leaving(&client, &organization));
    assert!(host.seen().is_empty());
}

/// A stop after a leave went, before its answer: as the app starts, it is
/// sent again as it went, and the host's word that this device is out,
/// with its log showing the leave, ends it here.
#[test]
fn a_leave_a_stop_cut_short_is_settled_as_the_app_starts() {
    let organization = Organization::new();
    let (host, client) = ready(&organization);
    host.then(lost());
    client
        .leave(&organization.member.kept, 7, &client_id())
        .unwrap_err();
    let first = host.seen();

    let entry = theos_leave(&organization);
    host.then(refused(3, revoked(entry.clone(), Vec::new())));
    host.then(opens(4, page(&[entry])));
    client.settle_leaves();
    let again = host.seen();
    assert_eq!(again[0].frames, first[1].frames);
    assert!(kept_now(&client, &organization).is_none());
    assert!(!leaving(&client, &organization));
}

/// A note no build of this app wrote can't be sent again: asked to leave,
/// the person is asked anew, and the new leave is what is noted.
#[test]
fn a_leave_noted_unreadably_is_signed_anew() {
    let organization = Organization::new();
    let (host, client) = ready(&organization);
    client
        .organizations
        .note(Note::Leaving, organization.member.kept.id(), b"not a leave")
        .unwrap();
    host.then(opens(3, done()));
    client
        .leave(&organization.member.kept, 7, &client_id())
        .unwrap();
    let sent = sent(&host);
    assert_eq!(sent[0]["read"], "members");
    assert_eq!(sent[1]["do"], "leave_organization");
    assert!(kept_now(&client, &organization).is_none());
    assert!(!leaving(&client, &organization));
}

/// A leave that could not be noted is not sent: a lost reply could then
/// leave nothing to send again.
#[cfg(unix)]
#[test]
fn a_leave_that_cannot_be_noted_is_not_sent() {
    let organization = Organization::new();
    let (host, client) = ready(&organization);
    let Some(_read_only) = saves_fail(&organization.member) else {
        return;
    };
    client
        .leave(&organization.member.kept, 7, &client_id())
        .unwrap_err();
    // Where nothing can be noted, no leave goes.
    assert!(sent(&host)
        .iter()
        .all(|document| document["do"] != "leave_organization"));
    assert!(kept_now(&client, &organization).is_some());
}

/// A reading drops the organization on the person's own leave only while
/// this device keeps that leave noted: one it once signed and no longer
/// keeps is no reason to (`Trust::was_removed`).
#[test]
fn a_reading_ends_it_on_its_own_leave_only_while_that_leave_is_noted() {
    let organization = Organization::new();
    let entry = theos_leave(&organization);
    let (host, client) = following(&organization);
    host.then(opens(2, page(&[entry])));
    assert!(matches!(
        client.follow(&organization.member.kept),
        Ok(Reading::Read { .. })
    ));
    assert!(kept_now(&client, &organization).is_some());

    let organization = Organization::new();
    let entry = theos_leave(&organization);
    let (host, client) = following(&organization);
    // Any note arms it: what it says is not what decides.
    client
        .organizations
        .note(Note::Leaving, organization.member.kept.id(), b"{}")
        .unwrap();
    host.then(opens(2, page(&[entry])));
    assert_eq!(
        client.follow(&organization.member.kept),
        Ok(Reading::Removed)
    );
    assert!(kept_now(&client, &organization).is_none());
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

/// A host that does not answer is kept silent from the first time, in the
/// sealed record, and its next answer drops that: what says since when it
/// has been. Only the host's own silence counts: this device's network, a
/// busy relay and a connection lost midway say nothing of it, and a refusal
/// is an answer.
#[test]
fn a_silent_host_is_kept_from_its_first_silence_until_it_answers() {
    use super::super::client::Silence;
    use dure_hub_client::HubClientError;
    use dure_hub_protocol::relay::RelayUnavailable;
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    let sealed = || {
        kept_now(&client, &organization)
            .unwrap()
            .joined()
            .progress
            .silent_since
    };
    assert_eq!(client.silence(kept), Silence::default());
    for step in [
        unreachable(),
        failing(HubClientError::Relay(RelayUnavailable::Busy)),
        failing(HubClientError::Relay(RelayUnavailable::Timeout)),
        lost(),
    ] {
        host.then(step);
        client.follow(kept).unwrap_err();
        assert_eq!(client.silence(kept), Silence::default());
        assert_eq!(sealed(), None);
    }
    host.then(failing(HubClientError::Relay(RelayUnavailable::Offline)));
    client.follow(kept).unwrap_err();
    let since = sealed().unwrap();
    assert_eq!(client.silence(kept).since_ms, Some(since));
    let first_latest = client.silence(kept).latest_ms.unwrap();
    // Silent again, any way: still since the first time, with nothing
    // written; nothing heard in between changes nothing.
    let written = kept_now(&client, &organization);
    for step in [
        failing(HubClientError::Silent),
        unreachable(),
        failing(HubClientError::NotThisHub("another certificate".into())),
    ] {
        host.then(step);
        client.follow(kept).unwrap_err();
        assert_eq!(client.silence(kept).since_ms, Some(since));
        assert!(client.silence(kept).latest_ms.unwrap() >= first_latest);
    }
    assert_eq!(kept_now(&client, &organization), written);
    // A refusal is the host's answer. Hellos so far: the follow's and the
    // lost one's.
    host.then(refused(
        3,
        json!({ "frame": "refused", "document": { "refused": "busy" } }),
    ));
    client.follow(kept).unwrap_err();
    assert_eq!(client.silence(kept), Silence::default());
    assert_eq!(sealed(), None);
    // So is one before it counted the hello: refused at the open.
    host.then(failing(HubClientError::Silent));
    client.follow(kept).unwrap_err();
    assert!(sealed().is_some());
    host.then(super::super::test_host::Step {
        signs: true,
        opened: None,
        ended: Err(HubClientError::Refused(super::super::test_host::frame(
            json!({ "frame": "refused", "document": { "refused": "busy" } }),
        ))),
    });
    client.follow(kept).unwrap_err();
    assert_eq!(client.silence(kept), Silence::default());
    assert_eq!(sealed(), None);
    host.then(failing(HubClientError::Silent));
    client.follow(kept).unwrap_err();
    assert!(sealed().is_some());
    // Hellos so far: the follow's, the lost one's, the refused two.
    host.then(opens(5, page(&[])));
    client.follow(kept).unwrap();
    assert_eq!(client.silence(kept), Silence::default());
    assert_eq!(sealed(), None);
}

/// A silence kept before the app started is no recent one: the run knows
/// only when it began until the host is silent again now. One kept from a
/// time still to come, the clock having been ahead, begins now.
#[test]
fn a_silence_is_recent_only_once_heard_in_this_run_and_never_from_the_future() {
    use dure_hub_client::HubClientError;
    let organization = Organization::new();
    let (host, client) = following(&organization);
    let kept = &organization.member.kept;
    host.then(failing(HubClientError::Silent));
    client.follow(kept).unwrap_err();
    let since = client.silence(kept).since_ms.unwrap();

    super::super::client::quit(&organization.member.organizations);
    let again = super::super::test_host::client(&organization.member, &host);
    assert_eq!(again.silence(kept).since_ms, Some(since));
    assert_eq!(again.silence(kept).latest_ms, None);
    host.then(failing(HubClientError::Silent));
    again.follow(kept).unwrap_err();
    assert_eq!(again.silence(kept).since_ms, Some(since));
    assert!(again.silence(kept).latest_ms.is_some());

    let ahead = super::super::now_ms() + 365 * 24 * 60 * 60 * 1000;
    organization
        .member
        .organizations
        .update_progress(kept, |progress| progress.silent_since = Some(ahead))
        .unwrap();
    super::super::client::quit(&organization.member.organizations);
    let later = super::super::test_host::client(&organization.member, &host);
    host.then(failing(HubClientError::Silent));
    later.follow(kept).unwrap_err();
    let now = super::super::now_ms();
    assert!(later.silence(kept).since_ms.unwrap() <= now);
    assert!(
        kept_now(&later, &organization)
            .unwrap()
            .joined()
            .progress
            .silent_since
            .unwrap()
            <= now
    );
}

/// Forgetting drops this device's record, keys and memory of the
/// organization, and what was noted of it, sending nothing.
#[test]
fn a_forgotten_workspace_leaves_nothing_here_and_sends_nothing() {
    let organization = Organization::new();
    let (host, client) = following(&organization);
    host.seen();
    let kept = &organization.member.kept;
    host.then(failing(dure_hub_client::HubClientError::Silent));
    client.follow(kept).unwrap_err();
    assert!(client.silence(kept).since_ms.is_some());
    host.seen();
    client.forget(kept).unwrap();
    assert!(kept_now(&client, &organization).is_none());
    assert_eq!(client.silence(kept), Default::default());
    assert!(host.seen().is_empty());
}
