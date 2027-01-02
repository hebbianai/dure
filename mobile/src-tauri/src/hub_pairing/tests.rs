//! The phone pairs with a test hub through its whole transport: the relay
//! greeting, the pinned TLS session, the greeting and the documents after it.
//! The hub keeps the rules of `dure_hub_protocol::redemption`.

use super::*;
use crate::hub_store::HubDocument;
use dure_hub_protocol::catalog::{self, HubCatalog, HUB_CATALOG_VERSION};
use dure_hub_protocol::hello::{self, HubRequest};
use dure_hub_protocol::relay::{RelayAnswer, RelayHello, MAX_RELAY_FRAME_BYTES};
use dure_hub_protocol::{fingerprint, frame, offer, redemption};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use std::collections::VecDeque;
use std::io::Write as _;
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SECRET: &str = "one-time-secret";
const SERVER_ID: &str = "server-1";

/// Where the next connection dies, as a network would kill it.
#[derive(Clone, Copy, PartialEq)]
enum Dies {
    /// The hub did what was asked, and nothing of its answer arrives.
    Unanswered,
    /// The acknowledgement arrives, and not the document after it.
    HalfAnswered,
    /// The same, and the hub ends the session itself.
    ClosedByTheHub,
}

/// What the hub knows. It redeems [`SECRET`] for one redemption.
#[derive(Default)]
struct Desk {
    /// Every greeting a phone got through, in order.
    greetings: Vec<(String, HubRequest)>,
    /// The redemption that used the code, and the device it registered.
    redeemed: Option<RedemptionId>,
    /// Registered devices, by token and label.
    devices: Vec<(String, String)>,
    /// One per connection to come; none once it is empty.
    dying: VecDeque<Option<Dies>>,
}

impl Desk {
    /// The acknowledged device's label and the document after it, or nothing
    /// for a greeting the hub refuses.
    fn answer(&mut self, token: &str, request: &HubRequest) -> Option<(String, Vec<u8>)> {
        let HubRequest::RedeemOfferV1 {
            redemption_id,
            device_label,
            ..
        } = request
        else {
            let (_, label) = self.devices.iter().find(|(known, _)| known == token)?;
            return Some((label.clone(), catalog::encode(&empty_catalog()).unwrap()));
        };
        if token != SECRET {
            return None;
        }
        match &self.redeemed {
            Some(first) if first != redemption_id => return None,
            Some(_) => {}
            None => {
                self.redeemed = Some(redemption_id.clone());
                self.devices
                    .push(("issued-token".into(), device_label.clone()));
            }
        }
        let (token, label) = self.devices.last()?;
        Some((label.clone(), redemption::encode(token).unwrap()))
    }
}

struct TestHub {
    relay: String,
    fingerprint: String,
    desk: Arc<Mutex<Desk>>,
}

impl TestHub {
    fn start() -> Self {
        let certified = rcgen::generate_simple_self_signed(vec!["hub.invalid".into()]).unwrap();
        let certificate = CertificateDer::from(certified.cert.der().to_vec());
        let fingerprint = fingerprint::of_der(&certificate);
        let key = PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(
            certified.signing_key.serialize_der(),
        ));
        let config = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![certificate], key)
            .unwrap(),
        );
        let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let relay = listener.local_addr().unwrap().to_string();
        let desk = Arc::new(Mutex::new(Desk::default()));
        let served = Arc::clone(&desk);
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                // A phone that leaves early fails its own test, not the hub.
                let _ = serve(stream.unwrap(), Arc::clone(&config), &served);
            }
        });
        Self {
            relay,
            fingerprint,
            desk,
        }
    }

    /// The code this hub draws, as the phone reads it.
    fn code(&self, grant: OfferGrant) -> HubOffer {
        let drawn = HubOffer {
            endpoint: "192.168.0.12:47823".into(),
            fingerprint: self.fingerprint.clone(),
            grant,
            box_label: "Laptop".into(),
            relay_endpoint: Some(self.relay.clone()),
            server_id: Some(SERVER_ID.into()),
            server_key_v1: false,
            direct_pairing_payload: Some("hmux-pair:1?a=192.168.0.12&p=47821".into()),
            host: Default::default(),
        };
        offer::decode(&offer::encode(&drawn)).unwrap()
    }

    fn one_time_code(&self) -> HubOffer {
        self.code(OfferGrant::Secret(SECRET.into()))
    }

    fn desk(&self) -> std::sync::MutexGuard<'_, Desk> {
        self.desk.lock().unwrap()
    }
}

/// One phone: the relay joins it to the hub, then everything is the hub's own.
fn serve(
    mut stream: TcpStream,
    config: Arc<rustls::ServerConfig>,
    desk: &Mutex<Desk>,
) -> Option<()> {
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .ok()?;
    let relayed: RelayHello = frame::read(&mut stream, MAX_RELAY_FRAME_BYTES).ok()?;
    assert_eq!(relayed.server_id, SERVER_ID);
    stream
        .write_all(&frame::encode(&RelayAnswer::Paired, MAX_RELAY_FRAME_BYTES).ok()?)
        .ok()?;

    let mut tls = rustls::StreamOwned::new(rustls::ServerConnection::new(config).ok()?, stream);
    let hello = hello::read_hello(&mut tls).ok()?;
    assert!(
        !hello.list_changes && hello.mark.is_none(),
        "pairing always reads a whole list"
    );
    let (answer, dies) = {
        let mut desk = desk.lock().unwrap();
        desk.greetings
            .push((hello.token.clone(), hello.request.clone()));
        let dies = desk.dying.pop_front().flatten();
        (desk.answer(&hello.token, &hello.request), dies)
    };
    // Returning drops the connection, as a lost network does: the phone sees
    // it end with no `close_notify`.
    if dies == Some(Dies::Unanswered) {
        return None;
    }
    if let Some((label, document)) = answer {
        tls.write_all(&hello::encode_ack("device-1", &label).ok()?)
            .ok()?;
        tls.flush().ok()?;
        if dies == Some(Dies::HalfAnswered) {
            return None;
        }
        if dies != Some(Dies::ClosedByTheHub) {
            tls.write_all(&document).ok()?;
        }
    }
    tls.conn.send_close_notify();
    tls.flush().ok()
}

fn empty_catalog() -> HubCatalog {
    HubCatalog {
        boxes: Vec::new(),
        held_hosts: false,
        needs_server_key: false,
        direct_hosts: None,
        changes: None,
        hub_catalog_version: HUB_CATALOG_VERSION,
        now_unix_ms: None,
        layout: None,
        push_registration: Some(2),
        sessions: Vec::new(),
        chat_sessions: Vec::new(),
        unreachable: Vec::new(),
        ssh_key_asks: Vec::new(),
        ssh_key_answer: false,
        folder_questions: Vec::new(),
        server_folder_questions: Vec::new(),
        folder_answer: false,
        personal: None,
        agent_spawn: None,
    }
}

/// This phone's list of computers.
struct Phone {
    root: tempfile::TempDir,
}

impl Phone {
    fn new() -> Self {
        Self {
            root: tempfile::tempdir().unwrap(),
        }
    }

    fn store(&self) -> std::path::PathBuf {
        self.root.path().join(hub_store::HUB_STORE_FILE)
    }

    fn saved(&self) -> Vec<HubEntry> {
        hub_store::load(&self.store()).unwrap().hubs
    }

    fn pair(&self, offer: &HubOffer) -> Result<HubProbe, CommandError> {
        self.connect(offer).map(|(probe, _)| probe)
    }

    fn connect(&self, offer: &HubOffer) -> Result<(HubProbe, Option<String>), CommandError> {
        pair(
            offer,
            "My phone",
            &self.store(),
            || Ok(()),
            || crate::server_key::public_key(&self.root.path().join("keys")),
        )
    }
}

#[test]
fn only_a_redemption_that_sent_the_key_skips_the_invitation() {
    for (flag, kept, token) in [
        (true, true, false),
        (true, false, false),
        (false, true, false),
        (true, true, true),
    ] {
        let hub = TestHub::start();
        let phone = Phone::new();
        let mut code = if token {
            hub.desk().devices.push(("drawn".into(), "Phone".into()));
            hub.code(OfferGrant::Token("drawn".into()))
        } else {
            hub.one_time_code()
        };
        code.server_key_v1 = flag;
        let keys = phone.root.path().join("keys");
        if !kept {
            std::fs::write(&keys, b"").unwrap();
        }
        let (probe, invitation) = phone.connect(&code).unwrap();
        let sent = flag && kept && !token;
        assert_eq!(probe.sent_server_key, sent);
        assert_eq!(invitation.is_none(), sent);
        let applied = phone.saved().remove(0).direct_hosts;
        assert_eq!(applied, sent.then(Vec::new));
        if !sent {
            assert!(invitation == code.direct_pairing_payload);
        }
        let desk = hub.desk();
        match &desk.greetings[0].1 {
            HubRequest::RedeemOfferV1 { public_key, .. } => {
                assert_eq!(public_key.is_some(), sent);
                if let Some(key) = public_key {
                    let device = crate::pairing_identity(&keys).unwrap();
                    assert!(device.public_openssh.starts_with(key.as_str()));
                    assert_eq!(key.as_str().split_whitespace().count(), 2);
                }
            }
            HubRequest::Catalog => assert!(token),
            _ => panic!("unexpected pairing request"),
        }
        if !flag || token {
            assert!(!keys.exists());
        }
    }
}

#[test]
fn a_repeated_redemption_sends_the_same_key_and_skips_the_invitation() {
    let hub = TestHub::start();
    let phone = Phone::new();
    let mut code = hub.one_time_code();
    code.server_key_v1 = true;
    hub.desk().dying.push_back(Some(Dies::Unanswered));
    assert!(phone.connect(&code).is_err());
    let (probe, invitation) = phone.connect(&code).unwrap();
    assert!(probe.sent_server_key);
    assert!(invitation.is_none());
    let desk = hub.desk();
    let keys: Vec<_> = desk
        .greetings
        .iter()
        .filter_map(|(_, request)| match request {
            HubRequest::RedeemOfferV1 { public_key, .. } => public_key.as_ref(),
            _ => None,
        })
        .collect();
    assert_eq!(keys.len(), 2);
    assert_eq!(keys[0], keys[1]);
}

/// The whole of it: the secret is sent once, to redeem; the computer lists the
/// phone by the name it gave; and what is saved is the token the computer
/// issued, never anything that was on its screen.
#[test]
fn a_one_time_code_becomes_the_token_the_computer_issues() {
    let hub = TestHub::start();
    let phone = Phone::new();

    let probe = phone.pair(&hub.one_time_code()).expect("paired");

    assert_eq!(probe.id, hub.fingerprint);
    assert_eq!(probe.device_label, "My phone");
    assert!(probe.list_error.is_none());
    let saved = phone.saved();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0].token, "issued-token");
    assert_eq!(saved[0].push_registration, Some(2));
    // Who this phone is there, for the sync that follows (`held_hosts`).
    assert!(saved[0].device_id.is_some());
    let stored = std::fs::read_to_string(phone.store()).unwrap();
    assert!(!stored.contains(SECRET), "{stored}");

    let desk = hub.desk();
    assert_eq!(desk.devices, [("issued-token".into(), "My phone".into())]);
    let tokens: Vec<&str> = desk.greetings.iter().map(|(token, _)| &**token).collect();
    assert_eq!(tokens, [SECRET, "issued-token"]);
    assert!(matches!(
        desk.greetings[0].1,
        HubRequest::RedeemOfferV1 { .. }
    ));
    assert_eq!(desk.greetings[1].1, HubRequest::Catalog);
}

#[test]
fn a_computer_without_an_ssh_invitation_pairs_without_a_server_error() {
    let hub = TestHub::start();
    let phone = Phone::new();
    let drawn = HubOffer {
        endpoint: "computer.invalid:0".into(),
        direct_pairing_payload: None,
        ..hub.one_time_code()
    };
    let scanned = offer::decode(&offer::encode(&drawn)).expect("one-time code");
    assert!(scanned.direct_pairing_payload.is_none());
    let probe = phone.pair(&scanned).expect("paired through the relay");
    assert!(probe.list_error.is_none());
    assert!(!probe.sent_server_key);
    assert!(probe.direct_pairing.is_none());
    assert!(probe.direct_pairing_error.is_none());
    assert_eq!(phone.saved()[0].endpoint, "computer.invalid:0");
}

/// Another phone was first, or the code expired: the hub closes on both the
/// same way. The person needs a new code, not "this device was revoked".
#[test]
fn a_code_the_computer_no_longer_takes_says_so_and_saves_nothing() {
    let hub = TestHub::start();
    hub.desk().redeemed = Some("another phone's redemption".to_string().into());
    let phone = Phone::new();

    let refused = phone.pair(&hub.one_time_code()).expect_err("refused");

    assert_eq!(refused.code, "hub_offer_spent");
    assert!(phone.saved().is_empty());
    assert_eq!(
        hub.desk().greetings.len(),
        1,
        "it went on after the refusal"
    );
}

/// The computer registered the phone and the answer was lost. Trying the same
/// code again finishes that pairing: one device, not a second one and not a
/// code that was used up by nobody.
#[test]
fn a_redemption_whose_answer_was_lost_is_finished_by_the_next_try() {
    for dies in [Dies::Unanswered, Dies::HalfAnswered, Dies::ClosedByTheHub] {
        let hub = TestHub::start();
        hub.desk().dying.push_back(Some(dies));
        let phone = Phone::new();

        let lost = phone.pair(&hub.one_time_code()).expect_err("lost");
        assert_eq!(lost.code, "hub_unreachable", "{}", lost.message);
        assert!(phone.saved().is_empty());
        assert_eq!(hub.desk().devices.len(), 1);

        phone.pair(&hub.one_time_code()).expect("paired");
        assert_eq!(phone.saved()[0].token, "issued-token");
        assert_eq!(hub.desk().devices.len(), 1);
    }
}

/// Redeemed, and then the first session list failed. The token exists nowhere
/// else and the code is used up, so the phone is paired, and says which part
/// failed: an error would send the person for a second code.
#[test]
fn a_pairing_survives_a_first_list_that_fails() {
    let hub = TestHub::start();
    hub.desk().dying.extend([None, Some(Dies::Unanswered)]);
    let phone = Phone::new();

    let probe = phone.pair(&hub.one_time_code()).expect("paired");

    assert_eq!(probe.id, hub.fingerprint);
    assert_eq!(
        probe.list_error.expect("the list failed").code,
        "hub_unreachable"
    );
    let saved = phone.saved();
    assert_eq!(saved[0].token, "issued-token");
    connect_to(&saved[0]).expect("the saved computer opens without the code");
    assert_eq!(hub.desk().devices.len(), 1);
}

/// A list that cannot take the computer is found before the code is spent:
/// afterwards the computer would list a phone that holds no token, and every
/// try would do it again.
#[test]
fn a_code_is_not_spent_on_a_pairing_this_phone_cannot_save() {
    let hub = TestHub::start();
    let code = hub.one_time_code();

    let unreadable = Phone::new();
    std::fs::write(unreadable.store(), b"{").unwrap();
    let refused = unreadable.pair(&code).expect_err("unreadable");
    assert_eq!(refused.code, "hub_store_unreadable");

    let newer = Phone::new();
    std::fs::write(newer.store(), br#"{"version":999,"hubs":[]}"#).unwrap();
    let refused = newer.pair(&code).expect_err("from a newer app");
    assert_eq!(refused.code, "hub_store_unsupported_version");

    let full = Phone::new();
    let mut document = HubDocument::default();
    let other = entry_for(&code, "another token".into());
    for id in 0.. {
        let id = format!("SHA256:{id}");
        let row = HubEntry {
            id,
            ..other.clone()
        };
        if hub_store::upsert(&mut document, row).is_err() {
            break;
        }
    }
    hub_store::save(&full.store(), &document).unwrap();
    let refused = full.pair(&code).expect_err("full");
    assert_eq!(refused.code, "hub_store_too_many");

    assert!(hub.desk().greetings.is_empty(), "the code was spent");

    // A computer that is already in a full list is paired again in its place.
    document.hubs[0].id = hub.fingerprint.clone();
    hub_store::save(&full.store(), &document).unwrap();
    full.pair(&code).expect("paired again");
    assert_eq!(full.saved()[0].token, "issued-token");
}

/// A device reset wins over a pairing that is under way. Before the redemption
/// it keeps the code unspent. While the first list is read, it ends the pairing:
/// a "paired" computer would not be in the list, and its servers would still be
/// given this phone's key.
#[test]
fn a_pairing_ends_when_the_device_is_reset() {
    // The steps that ask: before the redemption, saving the token, then either
    // saving what the list taught or going on without a list.
    for (resets_at, list_fails, greeted) in [(0, false, 0), (2, false, 2), (2, true, 2)] {
        let hub = TestHub::start();
        hub.desk()
            .dying
            .extend([None, list_fails.then_some(Dies::Unanswered)]);
        let phone = Phone::new();
        let asked = std::cell::Cell::new(0);
        let reset = || {
            let step = asked.replace(asked.get() + 1);
            if step < resets_at {
                return Ok(());
            }
            Err(crate::device_reset::DeviceResetError::MutationSuperseded.into())
        };

        let ended = pair(
            &hub.one_time_code(),
            "My phone",
            &phone.store(),
            reset,
            || None,
        )
        .expect_err("the reset ends it");

        assert_eq!(ended.code, "device_reset_superseded_mutation");
        assert_eq!(hub.desk().greetings.len(), greeted);
    }
}

/// Someone who photographed this hub's code gets the person to scan a code for
/// another computer with the same secret in it. That computer must not learn
/// the name this hub answers to: with the secret, the name is worth the token.
#[test]
fn another_computer_with_a_copied_secret_learns_another_name() {
    let (hub, other) = (TestHub::start(), TestHub::start());
    let phone = Phone::new();

    phone.pair(&other.one_time_code()).expect("paired");
    phone.pair(&hub.one_time_code()).expect("paired");

    assert!(other.desk().redeemed.is_some());
    assert!(other.desk().redeemed != hub.desk().redeemed);
}

/// The relay, or whoever answers in its place, is not the computer on the
/// screen. The secret is good for one use, so it must not be spent on them.
#[test]
fn the_secret_is_never_sent_to_another_computer() {
    let hub = TestHub::start();
    let mut code = hub.one_time_code();
    code.fingerprint = fingerprint::of_der(b"the computer on the screen");
    let phone = Phone::new();

    let refused = phone.pair(&code).expect_err("not that computer");

    assert_eq!(refused.code, "hub_not_this_machine");
    assert!(hub.desk().greetings.is_empty());
    assert!(phone.saved().is_empty());
}

/// A desktop from before one-time codes keeps pairing: its code holds the
/// token, nothing is redeemed, and the computer is saved once it answered.
#[test]
fn a_code_from_an_older_desktop_pairs_with_the_token_in_it() {
    let hub = TestHub::start();
    let code = hub.code(OfferGrant::Token("drawn-token".into()));
    let phone = Phone::new();

    phone.pair(&code).expect_err("not registered yet");
    assert!(phone.saved().is_empty());

    hub.desk()
        .devices
        .push(("drawn-token".into(), "My phone".into()));
    phone.pair(&code).expect("paired");

    assert_eq!(phone.saved()[0].token, "drawn-token");
    assert!(hub
        .desk()
        .greetings
        .iter()
        .all(|(_, request)| *request == HubRequest::Catalog));
}

#[test]
fn a_redemption_is_named_once_per_code_and_computer() {
    let name = |fingerprint: &str, secret: &str| {
        serde_json::to_value(redemption_id(fingerprint, secret).unwrap()).unwrap()
    };
    let first = name("SHA256:a", SECRET);

    assert_eq!(name("SHA256:a", SECRET), first);
    assert_ne!(name("SHA256:a", "another secret"), first);
    assert_ne!(name("SHA256:b", SECRET), first);
    let written = first.as_str().expect("text");
    assert_eq!(written.len(), 43, "32 bytes: as hard to guess as a token");
}

/// A full Host's own hub's code pairs (#2247), also one a later build wrote
/// with fields this one doesn't know. The phone keeps the account the code
/// names, which tells that Host's rows apart, and names itself at the
/// computer that drew the code by the device that computer knows it as.
#[test]
fn a_hosts_own_code_keeps_its_account_and_names_the_phone_at_its_computer() {
    let laptop = TestHub::start();
    let host = TestHub::start();
    let phone = Phone::new();
    phone.pair(&laptop.one_time_code()).expect("the laptop");
    let account = offer::HostMachine {
        user: "dev".into(),
        host_key_fingerprints: vec![fingerprint::of_der(b"an ssh host key")],
    };
    let drawn = HubOffer {
        direct_pairing_payload: None,
        server_key_v1: true,
        host: offer::HostPairing {
            field_version: Some(offer::HOST_PAIRING_FIELDS),
            machine: Some(account.clone()),
            drawn_by: Some(laptop.fingerprint.clone()),
        },
        ..host.one_time_code()
    };
    let mut body = serde_json::to_value(&drawn).unwrap();
    body["field_version"] = 9.into();
    body["a_later_field"] = serde_json::json!({ "kind": "a_later_kind" });
    let scanned = format!(
        "{}?o={}",
        offer::PAIRING_SCHEME_V5,
        base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(serde_json::to_vec(&body).unwrap())
    );

    let (probe, invitation) = phone
        .connect(&offer::decode(&scanned).unwrap())
        .expect("the Host");
    assert!(!probe.sent_server_key);
    assert!(invitation.is_none());

    let saved = phone.saved();
    let kept = |id: &str| saved.iter().find(|hub| hub.id == id).unwrap();
    assert_eq!(kept(&host.fingerprint).account, Some(account));
    assert_eq!(kept(&laptop.fingerprint).account, None);
    assert_eq!(
        kept(&laptop.fingerprint).device_id.as_deref(),
        Some("device-1")
    );
    let desk = host.desk();
    assert!(matches!(
        desk.greetings[0].1,
        HubRequest::RedeemOfferV1 {
            public_key: None,
            ..
        }
    ));
    let HubRequest::RedeemOfferV1 { known_as, .. } = &desk.greetings[0].1 else {
        panic!("the Host's code is redeemed first");
    };
    assert_eq!(
        known_as,
        &Some(KnownAs {
            computer: laptop.fingerprint.clone(),
            device_id: "device-1".into(),
        })
    );
}
