//! Harbor: one organization the real backend hosts, whose members joined as
//! people do, with the calls a member's app makes.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use dure_hub_client::team::{CommandCall, JoinCall, TeamClocks, TeamHost};
use dure_hub_client::{HubAddress, HubClientError, HubPin};
use dure_team::frame::{FromHost, ToHost};
use dure_team::host::{Command, HostFrame, JoinerFrame, Newcomer, Reply, RequestFrame};
use dure_team::id::{ClientId, DeviceKind, Handle, KeystoreClass, OrgId, RoleName};
use dure_team::identity::{
    Attestation, Change, CommittedJoin, Departed, DeviceCertificate, Entry, Invitation, JoinAnswer,
    Joiner, JoinerKeys, LogEntry, LogHead, Member as Certified, MemberDevice, Opener, PublicKey,
    Random, SentCommand, Session, Signed,
};
use dure_team_qa::{Clocks, HostUnderTest, Member};
use serde_json::{Value, json};

use crate::backend::Backend;
use crate::keys::{Keys, Party, pinned};

const OWNER: &str = "organization.owner";
const MEMBER: &str = "organization.member";

/// How long the backend has to reach the relay with the team's link.
const REACHED_WITHIN: Duration = Duration::from_secs(30);

pub struct Harbor {
    backend: Mutex<Backend>,
    team: TeamHost,
    phone: HubAddress,
    organization: OrgId,
    clocks: Clocks,
    owner: Party,
    /// The newest entry of the membership log. Whoever changes it holds it
    /// until the host has the next one.
    newest: Mutex<LogEntry>,
    members: Mutex<Vec<Party>>,
    requests: AtomicU64,
}

impl Harbor {
    /// Mina founds Harbor on a backend of its own behind `relay`, and seals it.
    pub fn found(relay: &str, clocks: Clocks) -> Self {
        let backend = Backend::start();
        let ask = |operation: &str, body: Value| {
            let answer = backend.ask(operation, body);
            answer.unwrap_or_else(|error| panic!("{operation}: {error}"))
        };
        let enabled = ask(
            "phone_hub.enable",
            json!({ "relayEndpoint": relay, "ownerChannel": "stable" }),
        );
        let address = |server_id: &Value, fingerprint: &Value| HubAddress {
            relay_endpoint: relay.to_owned(),
            server_id: server_id.as_str().expect("a relay id").to_owned(),
            pin: HubPin::new(fingerprint.as_str().expect("a fingerprint")).expect("a pin"),
        };
        let phone = address(&enabled["serverId"], &enabled["fingerprint"]);

        let keys = Arc::new(Keys::default());
        let (person_key, device_key) = (keys.make(), keys.make());
        let created = ask(
            "phone_hub.team_create",
            json!({
                "clientId": "c-found",
                "name": "Harbor",
                "displayName": "Mina",
                "personKey": person_key,
                "deviceKey": device_key,
                "deviceKind": DeviceKind::DESKTOP,
                "keystoreClass": KeystoreClass::OS_BOUND,
            }),
        );
        let given = |field: &str| created[field].clone();
        let organization: OrgId = serde_json::from_value(given("organizationId")).unwrap();
        let owner = Party {
            principal: serde_json::from_value(given("principal")).unwrap(),
            device: serde_json::from_value(given("device")).unwrap(),
            person_key,
            device_key,
            keys,
        };
        let handle: Handle = serde_json::from_value(given("handle")).unwrap();

        let first = signed_entry(
            &organization,
            &owner,
            LogHead::START,
            certified(&owner, &owner, OWNER, handle, "Mina"),
        );
        let device_certificate = device_certificate(&organization, &owner);
        let seal = Command::Seal {
            certificate: Box::new(first.clone()),
            device_certificate: Box::new(device_certificate),
        };
        let client_id = ClientId::new("c-seal").unwrap();
        let (command, attestation) = attested(&organization, &owner, &client_id, &seal);
        let sealed = ask(
            "phone_hub.team_seal",
            json!({
                "organizationId": organization,
                "clientId": client_id,
                "command": String::from_utf8(command).unwrap(),
                "attestation": attestation,
            }),
        );
        assert!(sealed.get("refused").is_none(), "{sealed}");

        let team = TeamHost {
            address: address(
                &created["host"]["serverId"],
                &created["host"]["fingerprint"],
            ),
            organization_id: organization.as_str().to_owned(),
            clocks: TeamClocks::default(),
        };
        let harbor = Self {
            backend: Mutex::new(backend),
            team,
            phone,
            organization,
            clocks,
            owner,
            newest: Mutex::new(first),
            members: Mutex::default(),
            requests: AtomicU64::default(),
        };
        harbor.reached();
        harbor
    }

    /// Waits until Mina's device gets through to the host: the team's link
    /// registers with the relay once there is an organization.
    fn reached(&self) {
        let deadline = Instant::now() + REACHED_WITHIN;
        while let Err(error) = CommandCall::open(&self.team, "c-there", self.signs(&self.owner)) {
            assert!(
                Instant::now() < deadline,
                "nobody gets through to the host: {error:?}"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    /// Signs a session's hello as `party`'s device.
    fn signs<'a>(
        &'a self,
        party: &'a Party,
    ) -> impl FnOnce(&[u8; 32]) -> Result<String, String> + 'a {
        let opener = Opener::Device(party.device.clone());
        self.opens(opener, &party.keys, party.device_key)
    }

    fn opens<'a>(
        &'a self,
        opener: Opener,
        keys: &'a Keys,
        key: PublicKey,
    ) -> impl FnOnce(&[u8; 32]) -> Result<String, String> + 'a {
        move |exported| {
            let session = Session {
                organization: self.organization.clone(),
                host: pinned(self.team.address.pin.as_str()),
                exported: *exported,
            };
            Ok(keys.token(opener, &session, &key))
        }
    }

    /// Sends `command` from `party`'s device, with them there.
    fn command(&self, party: &Party, command: &Command) -> Reply {
        let number = self.requests.fetch_add(1, Ordering::Relaxed);
        let client_id = ClientId::new(format!("c-{number}")).unwrap();
        let (frame, attestation) = attested(&self.organization, party, &client_id, command);
        let attestation = serde_json::to_vec(&ToHost::<Value>::Attestation(attestation)).unwrap();
        let sent = CommandCall::open(&self.team, client_id.as_str(), self.signs(party))
            .and_then(|call| call.send(&frame, &attestation));
        match serde_json::from_slice(&took(sent)) {
            Ok(FromHost::<Reply, Value>::Reply { document }) => document,
            other => panic!("not a reply: {other:?}"),
        }
    }

    /// Someone new joins by an invite of Mina's, and she lets them in.
    fn join(&self) -> Party {
        let keys = &self.owner.keys;
        let invite_key = keys.make();
        let invitation = Invitation {
            by: self.owner.principal.clone(),
            key: invite_key,
            role: RoleName::new(MEMBER).unwrap(),
            conversations: Vec::new(),
            expires_at_ms: now_ms() + 60 * 60 * 1_000,
        };
        let statement = Signed::sign(
            invitation,
            &self.organization,
            keys.as_ref(),
            &self.owner.person_key,
        )
        .unwrap();
        let Reply::Invited { invite } = self.command(&self.owner, &Command::Invite { statement })
        else {
            panic!("not invited");
        };

        // Their app commits, is named, and asks to be let in.
        let person = Newcomer {
            display_name: "Theo".to_owned(),
            person_key: keys.make(),
            device_key: keys.make(),
            device_kind: DeviceKind::new(DeviceKind::DESKTOP).unwrap(),
            keystore_class: KeystoreClass::new(KeystoreClass::OS_BOUND).unwrap(),
        };
        let joining = JoinerKeys {
            invite_key,
            person_key: person.person_key,
            device_key: person.device_key,
            random: Random::new([5; 32]),
        };
        let commitment = joining.commitment();
        let commit = serde_json::to_vec(&JoinerFrame::Commit { commitment }).unwrap();
        let opener = Opener::Invite(invite);
        let (challenge, asking) = took(
            JoinCall::open(&self.team, self.opens(opener, keys, invite_key))
                .and_then(|call| call.commit(&commit)),
        );
        let HostFrame::Challenge(named) = serde_json::from_slice(&challenge).unwrap() else {
            panic!("not challenged");
        };
        let party = Party {
            principal: named.principal.clone(),
            device: named.device.clone(),
            person_key: person.person_key,
            device_key: person.device_key,
            keys: Arc::clone(keys),
        };
        let joiner = Joiner {
            principal: named.principal.clone(),
            device: named.device.clone(),
            person_key: person.person_key,
            device_key: person.device_key,
            display_name: person.display_name.clone(),
            device_kind: person.device_kind.clone(),
            keystore_class: person.keystore_class.clone(),
        };
        let request = Signed::sign(
            joiner.clone(),
            &self.organization,
            keys.as_ref(),
            &invite_key,
        )
        .unwrap();
        let request = JoinerFrame::Request(Box::new(RequestFrame {
            joiner: person.clone(),
            device_certificate: device_certificate(&self.organization, &party).signature,
            join_request: request.signature,
        }));
        let joined = took(asking.request(&serde_json::to_vec(&request).unwrap()));
        let HostFrame::Joined { handle } = serde_json::from_slice(&joined).unwrap() else {
            panic!("not joined");
        };

        // Mina's app answers, theirs shows what it committed to, and she
        // signs them in.
        let committed = CommittedJoin {
            invite_key: &invite_key,
            commitment: &commitment,
            joiner: &joiner,
        };
        let answer = JoinAnswer::sign(
            &committed,
            Random::new([6; 32]),
            // Ed25519 signs alike every time: this is the one that sealed Harbor.
            device_certificate(&self.organization, &self.owner),
            &self.organization,
            keys.as_ref(),
        )
        .unwrap();
        self.command(
            &self.owner,
            &Command::AnswerJoin {
                principal: party.principal.clone(),
                answer: Box::new(answer),
            },
        );
        self.command(
            &party,
            &Command::RevealJoin {
                random: joining.random,
            },
        );
        self.next_entry(
            certified(&self.owner, &party, MEMBER, handle, &person.display_name),
            |entry| Command::ConfirmMember { certificate: entry },
        );
        self.members().push(party.clone());
        party
    }

    /// Mina signs the next entry of the log and sends it as `command` carries
    /// it.
    fn next_entry(&self, change: Change, command: impl FnOnce(Box<LogEntry>) -> Command) {
        let mut newest = self.newest.lock().unwrap_or_else(PoisonError::into_inner);
        let head = LogHead {
            seq: newest.statement.seq,
            hash: newest.hash(&self.organization).unwrap(),
        };
        let entry = signed_entry(&self.organization, &self.owner, head, change);
        self.command(&self.owner, &command(Box::new(entry.clone())));
        *newest = entry;
    }

    fn members(&self) -> std::sync::MutexGuard<'_, Vec<Party>> {
        self.members.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl HostUnderTest for Harbor {
    fn team_address(&self) -> &HubAddress {
        &self.team.address
    }

    fn phone_address(&self) -> &HubAddress {
        &self.phone
    }

    fn organization_id(&self) -> &str {
        &self.team.organization_id
    }

    fn clocks(&self) -> Clocks {
        self.clocks
    }

    fn owner(&self) -> Member {
        member(self.owner.clone())
    }

    fn admit(&self) -> Member {
        member(self.join())
    }

    fn remove(&self, member: &Member) {
        let party = {
            let mut members = self.members();
            let at = members
                .iter()
                .position(|party| party.device.as_str() == member.device_id());
            members.swap_remove(at.expect("a member of Harbor"))
        };
        let removal = Change::Removal {
            by: self.owner.principal.clone(),
            departed: Departed {
                principal: party.principal,
                person_key: party.person_key,
                at_ms: now_ms(),
            },
        };
        self.next_entry(removal, |entry| Command::RemoveMember { statement: entry });
    }

    /// The same backend with its team link off, which a device at the relay
    /// can't tell from a build without one: its phone id is registered and its
    /// team id no more.
    fn downgrade(&self) {
        let mut backend = self.backend.lock().unwrap_or_else(PoisonError::into_inner);
        backend.restart_without_team_link();
    }
}

fn member(party: Party) -> Member {
    Member {
        credential: Arc::new(party),
    }
}

/// A member already watching when the app switches to protected keys loses
/// the connection and cannot get back in, even after the relay reconnects.
#[test]
fn team_protection_disconnects_the_trial_member_and_refuses_reentry() {
    use dure_team_qa::device::Ending;
    use dure_team_qa::line::End;
    use dure_team_qa::scenarios::Watcher;

    let harbor = crate::harbor(Clocks::CONTRACT);
    let party = harbor.join();
    let mut watch = Watcher::open(&harbor, &member(party.clone())).unwrap();
    let backend = harbor.backend.lock().unwrap();
    let switched = backend.ask("phone_hub.team_protect", json!({})).unwrap();
    assert_eq!(switched["organizations"], json!([]));
    let (_, ending) = watch.until_end(Duration::from_secs(10));
    assert!(matches!(
        ending,
        Some(Ending::After(End::Closed | End::Lost(_)))
    ));
    let names = || {
        backend
            .ask("phone_hub.team_protect", json!({ "listTrial": true }))
            .unwrap()
    };
    let retired = names();
    assert_eq!(
        retired,
        json!({
            "schemaVersion": 1,
            "organizations": [{ "organizationId": harbor.organization, "name": "Harbor" }],
        })
    );
    let deadline = Instant::now() + REACHED_WITHIN;
    loop {
        match CommandCall::open(&harbor.team, "c-again", harbor.signs(&party)) {
            Err(HubClientError::Silent) => break,
            Ok(_) => panic!("the trial member was admitted again"),
            Err(error) => {
                assert!(
                    Instant::now() < deadline,
                    "the host did not return: {error:?}"
                );
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
    let listed = backend.ask("phone_hub.team_list", json!({})).unwrap();
    assert_eq!(listed["organizations"], json!([]));
    assert_eq!(names(), retired);
}

/// What the host gave a call, which it must not have refused.
fn took<T>(given: Result<T, HubClientError>) -> T {
    given.unwrap_or_else(|error| match error {
        HubClientError::Refused(frame) => {
            panic!("refused: {}", String::from_utf8_lossy(&frame))
        }
        error => panic!("no answer: {error:?}"),
    })
}

/// `by`'s word that `whom` is in, with `role`.
fn certified(by: &Party, whom: &Party, role: &str, handle: Handle, name: &str) -> Change {
    Change::Member {
        by: by.principal.clone(),
        member: Certified {
            principal: whom.principal.clone(),
            person_key: whom.person_key,
            role: RoleName::new(role).unwrap(),
            handle,
            display_name: name.to_owned(),
        },
    }
}

/// The entry of the log after `head`, signed by `by`.
fn signed_entry(organization: &OrgId, by: &Party, head: LogHead, change: Change) -> LogEntry {
    let entry = Entry {
        seq: head.seq + 1,
        prev: head.hash,
        change,
    };
    Signed::sign(entry, organization, by.keys.as_ref(), &by.person_key).unwrap()
}

/// `party`'s word that their device is theirs.
fn device_certificate(organization: &OrgId, party: &Party) -> DeviceCertificate {
    let device = MemberDevice {
        principal: party.principal.clone(),
        device: party.device.clone(),
        device_key: party.device_key,
        device_kind: DeviceKind::new(DeviceKind::DESKTOP).unwrap(),
        keystore_class: KeystoreClass::new(KeystoreClass::OS_BOUND).unwrap(),
    };
    Signed::sign(device, organization, party.keys.as_ref(), &party.person_key).unwrap()
}

/// The command frame `party`'s device writes for `client_id`, and its word
/// that it did, with the person there.
fn attested(
    organization: &OrgId,
    party: &Party,
    client_id: &ClientId,
    command: &Command,
) -> (Vec<u8>, Attestation) {
    let frame = serde_json::to_vec(&ToHost::Command {
        requires: Vec::new(),
        document: command,
    })
    .unwrap();
    let sent = SentCommand {
        organization,
        client_id,
        bytes: &frame,
    };
    let device = party.device.clone();
    let attestation =
        Attestation::sign(&sent, device, true, party.keys.as_ref(), &party.device_key).unwrap();
    (frame, attestation)
}

fn now_ms() -> u64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH).unwrap();
    u64::try_from(since.as_millis()).unwrap()
}
