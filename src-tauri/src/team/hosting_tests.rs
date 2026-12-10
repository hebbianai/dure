use std::cell::RefCell;

use super::super::keystore::test_file_store;
use super::super::record::Organizations;
use super::*;

/// A hub that answers as scripted, and says what it was asked.
struct Scripted {
    seal: Result<Value, HostingError>,
    asked: RefCell<Vec<(String, Value)>>,
}

impl Scripted {
    fn sealing(seal: Result<Value, HostingError>) -> Self {
        Self {
            seal,
            asked: RefCell::new(Vec::new()),
        }
    }

    fn asked(&self) -> Vec<String> {
        self.asked
            .borrow()
            .iter()
            .map(|(op, _)| op.clone())
            .collect()
    }
}

impl HostingHub for Scripted {
    fn team_create(&self, request: &Value) -> Result<Value, HostingError> {
        self.asked
            .borrow_mut()
            .push(("create".into(), request.clone()));
        Ok(json!({
            "organizationId": "org-harbor",
            "principal": "prn-ada",
            "device": "mdev-ada1",
            "handle": "ada",
            "host": {
                "serverId": "server-1",
                "fingerprint": format!("SHA256:{}", "A".repeat(43)),
                "relay": "relay.example:443",
            },
        }))
    }

    fn team_seal(&self, request: &Value) -> Result<Value, HostingError> {
        self.asked
            .borrow_mut()
            .push(("seal".into(), request.clone()));
        self.seal.clone()
    }

    fn team_delete(&self, organization: &OrgId) -> Result<(), HostingError> {
        self.asked
            .borrow_mut()
            .push(("delete".into(), json!(organization)));
        Ok(())
    }
}

fn founding() -> Founding {
    Founding {
        name: "Harbor".into(),
        display_name: "Ada".into(),
        device_kind: DeviceKind::new(DeviceKind::DESKTOP).unwrap(),
        client_id: ClientId::new("found-1").unwrap(),
    }
}

/// A device with no organization yet, on a test keystore: nobody is asked.
fn device() -> (tempfile::TempDir, DeviceClient) {
    let (home, keystore) = test_file_store();
    let organizations = Organizations::new(home.path(), keystore);
    (home, DeviceClient::new(organizations))
}

#[test]
fn an_owner_founds_an_organization_and_seals_it_with_the_keys_it_made() {
    let (_home, client) = device();
    let hub = Scripted::sealing(Ok(json!({ "reply": { "reply": "done" } })));
    let kept = found(&client, &hub, &founding(), seal_window()).unwrap();
    assert_eq!(hub.asked(), ["create", "seal"]);
    let asked = hub.asked.borrow();
    // The founding names the keys this app made, which the record keeps.
    let joined = kept.joined();
    assert_eq!(joined.name, "Harbor");
    assert_eq!(
        asked[0].1["personKey"],
        json!(joined.person_key.to_string())
    );
    assert_eq!(
        asked[0].1["deviceKey"],
        json!(joined.device_key.to_string())
    );
    assert_eq!(joined.root_key, joined.person_key);
    assert!(joined.founded_here());
    // The seal is the command frame as signed, with its attestation.
    let seal = &asked[1].1;
    assert_eq!(seal["organizationId"], "org-harbor");
    let command: Value = serde_json::from_str(seal["command"].as_str().unwrap()).unwrap();
    assert_eq!(command["document"]["do"], "seal", "{command}");
    assert!(seal["attestation"].is_object());
    assert!(client
        .organizations
        .find(&OrgId::new("org-harbor").unwrap())
        .unwrap()
        .is_some());
}

#[test]
fn a_refused_seal_takes_the_organization_back_out_and_leaves_nothing_here() {
    let (_home, client) = device();
    let hub = Scripted::sealing(Ok(json!({ "refused": { "refused": "seal_late" } })));
    let failed = found(&client, &hub, &founding(), seal_window()).unwrap_err();
    assert!(matches!(failed, NotFounded::Hub(HostingError::Refused(_))));
    assert_eq!(hub.asked(), ["create", "seal", "delete"]);
    assert!(client
        .organizations
        .find(&OrgId::new("org-harbor").unwrap())
        .unwrap()
        .is_none());
}

#[test]
fn a_seal_past_the_hub_s_window_is_not_sent() {
    let (_home, client) = device();
    let hub = Scripted::sealing(Ok(json!({ "reply": { "reply": "done" } })));
    let failed = found(&client, &hub, &founding(), Duration::ZERO).unwrap_err();
    assert!(matches!(failed, NotFounded::Late));
    assert_eq!(hub.asked(), ["create", "delete"]);
    assert!(client
        .organizations
        .find(&OrgId::new("org-harbor").unwrap())
        .unwrap()
        .is_none());
}

/// Deleting at this computer's hub forgets only what this device founded:
/// a membership it joined is rooted in its founder's key, never its own.
#[test]
fn a_record_this_device_joined_is_never_one_it_founded() {
    let organization = super::super::test_host::Organization::new();
    assert!(!organization.member.kept.joined().founded_here());
}
