//! Credentials, certificates and signatures: what each one opens or proves,
//! and what it does not.

mod support;

use dure_team::id::{
    ClientId, DeviceId, DeviceKind, Handle, InviteId, KeystoreClass, OrgId, PrincipalId,
    ResourceId, RoleName,
};
use dure_team::identity::{
    Attestation, Author, Credential, Departed, Departure, DepartureKind, DeviceCertificate,
    HostFingerprint, KeyUses, Malformed, Member, MemberCertificate, MemberDevice, MessageName,
    MessageSignature, NotSigned, Opener, PublicKey, SentCommand, Session, Signed, Trust,
    Unverified, Version, Written,
};
use support::keys::TestKeys;

const SENT_AT_MS: u64 = 1_000;

fn organization() -> OrgId {
    OrgId::new("org-harbor").expect("valid")
}

fn device(id: &str) -> DeviceId {
    DeviceId::new(id).expect("valid")
}

/// Mina owns Harbor. Theo and Zoe are members. Every key is held in one
/// place, so a test can also sign what it should not.
struct Harbor {
    organization: OrgId,
    owner_key: PublicKey,
    keys: TestKeys,
}

impl Harbor {
    fn new() -> Self {
        let mut keys = TestKeys::default();
        for name in ["theo", "theo-device", "zoe", "zoe-device"] {
            keys.make(name);
        }
        Self {
            organization: organization(),
            owner_key: keys.make("mina"),
            keys,
        }
    }

    fn trust(&self) -> Trust<'_> {
        Trust {
            organization: &self.organization,
            owner_key: &self.owner_key,
            keys: &self.keys,
        }
    }

    fn member_as(&self, name: &str, role: &str, signer: &str) -> MemberCertificate {
        let member = Member {
            principal: PrincipalId::new(format!("prn-{name}")).expect("valid"),
            person_key: TestKeys::public(name),
            role: RoleName::new(role).expect("valid"),
            handle: Handle::new(name).expect("valid"),
            display_name: name.to_uppercase(),
            serial: 1,
        };
        self.signed(member, signer)
    }

    fn member(&self, name: &str) -> MemberCertificate {
        self.member_as(name, "organization.member", "mina")
    }

    fn device_of(&self, name: &str, signer: &str) -> DeviceCertificate {
        let certified = MemberDevice {
            principal: PrincipalId::new(format!("prn-{name}")).expect("valid"),
            device: device(&format!("mdev-{name}")),
            device_key: TestKeys::public(&format!("{name}-device")),
            device_kind: DeviceKind::new("desktop").expect("valid"),
            keystore_class: KeystoreClass::new("os_bound").expect("valid"),
        };
        self.signed(certified, signer)
    }

    fn gone(&self, name: &str, kind: DepartureKind, at_ms: u64, signer: &str) -> Departure {
        let departed = Departed {
            kind,
            principal: PrincipalId::new(format!("prn-{name}")).expect("valid"),
            person_key: TestKeys::public(name),
            at_ms,
        };
        self.signed(departed, signer)
    }

    fn signed<T: dure_team::identity::Statement>(&self, statement: T, signer: &str) -> Signed<T> {
        let key = TestKeys::public(signer);
        Signed::sign(statement, &self.organization, &self.keys, &key).expect("the key is held")
    }
}

/// A message's parts, owned, so that a test can change one of them.
#[derive(Clone)]
struct Parts {
    name: MessageName,
    conversation: ResourceId,
    thread_root: Option<MessageName>,
    sent_at_ms: u64,
    body: String,
    mentions: Vec<PrincipalId>,
}

impl Parts {
    fn by(name: &str) -> Self {
        Self {
            name: message_name(name, "c-1"),
            conversation: ResourceId::new("cnv-general").expect("valid"),
            thread_root: Some(message_name("mina", "c-9")),
            sent_at_ms: SENT_AT_MS,
            body: "Yes.".to_string(),
            mentions: vec![PrincipalId::new("prn-mina").expect("valid")],
        }
    }

    fn written(&self) -> Written<'_> {
        Written {
            name: &self.name,
            conversation: &self.conversation,
            thread_root: self.thread_root.as_ref(),
            sent_at_ms: self.sent_at_ms,
            body: &self.body,
            mentions: &self.mentions,
        }
    }

    fn signed(&self, harbor: &Harbor, version: Version, signer: &str) -> MessageSignature {
        let key = TestKeys::public(signer);
        self.written()
            .sign(&harbor.organization, version, &harbor.keys, &key)
            .expect("the key is held and the version holds")
    }
}

fn message_name(by: &str, client_id: &str) -> MessageName {
    MessageName {
        principal: PrincipalId::new(format!("prn-{by}")).expect("valid"),
        device: device(&format!("mdev-{by}")),
        client_id: ClientId::new(client_id).expect("valid"),
    }
}

fn edit(by: &str, revision: u64, edited_at_ms: u64) -> Version {
    Version {
        by: device(by),
        revision,
        edited_at_ms: Some(edited_at_ms),
    }
}

fn session() -> Session {
    Session {
        organization: organization(),
        host: HostFingerprint::new([7; 32]),
        exported: [9; 32],
    }
}

#[test]
fn a_credential_opens_only_the_session_it_was_made_for() {
    let mut keys = TestKeys::default();
    let key = keys.make("theo-device");
    let opener = Opener::Device(device("mdev-theo"));
    let credential = Credential::sign(opener, &session(), &keys, &key).expect("the key is held");
    assert!(credential.opens(&session(), &key, &keys));

    let elsewhere = [
        Session {
            organization: OrgId::new("org-quay").expect("valid"),
            ..session()
        },
        Session {
            host: HostFingerprint::new([8; 32]),
            ..session()
        },
        Session {
            exported: [10; 32],
            ..session()
        },
    ];
    for other in elsewhere {
        assert!(!credential.opens(&other, &key, &keys), "{other:?}");
    }
    assert!(!credential.opens(&session(), &TestKeys::public("zoe-device"), &keys));
}

#[test]
fn a_device_s_credential_is_not_an_invite_s() {
    let mut keys = TestKeys::default();
    let key = keys.make("one key for both");
    let signed = Credential::sign(
        Opener::Invite(InviteId::new("mdev-theo").expect("valid")),
        &session(),
        &keys,
        &key,
    )
    .expect("the key is held");
    let passed_off = Credential {
        opener: Opener::Device(device("mdev-theo")),
        ..signed.clone()
    };
    assert!(signed.opens(&session(), &key, &keys));
    assert!(!passed_off.opens(&session(), &key, &keys));
}

#[test]
fn a_credential_s_text_reads_back_and_has_one_spelling() {
    let mut keys = TestKeys::default();
    let key = keys.make("any");
    // An id may hold a dot: only the last one divides.
    for opener in [
        Opener::Device(device("mdev-a.b")),
        Opener::Invite(InviteId::new("inv.7.f").expect("valid")),
    ] {
        let credential =
            Credential::sign(opener, &session(), &keys, &key).expect("the key is held");
        let text = credential.to_string();
        assert!(Credential::claims(&text));
        assert_eq!(Credential::parse(&text), Ok(credential));
    }

    let signature = "ab".repeat(64);
    for (text, reason) in [
        (format!("dk2.mdev-a.{signature}"), Malformed::Scheme),
        (signature.clone(), Malformed::Scheme),
        (format!("dk1.{signature}"), Malformed::Length),
        // A paired phone's id is not a member device's.
        (format!("dk1.device_a.{signature}"), Malformed::Id),
        (format!("dk1.mdev-a b.{signature}"), Malformed::Id),
        (format!("inv1..{signature}"), Malformed::Id),
        (
            format!("dk1.mdev-a.{}", signature.to_uppercase()),
            Malformed::NotHex,
        ),
        (format!("dk1.mdev-a.{}", &signature[2..]), Malformed::Length),
    ] {
        assert_eq!(Credential::parse(&text), Err(reason), "{text}");
    }
}

#[test]
fn a_count_above_what_the_app_asked_shows_that_its_key_was_used_elsewhere() {
    let mut uses = KeyUses::default();
    uses.ask();
    assert!(!uses.opened(1));
    uses.ask();
    assert!(uses.opened(3), "the host counted one the app never asked");
    // Said once: it counts from there.
    uses.ask();
    assert!(!uses.opened(4));

    // One of these never reached the host, which hides a foreign use, but
    // only until the next answer.
    uses.ask();
    uses.ask();
    assert!(!uses.opened(6));
    uses.ask();
    assert!(uses.opened(8));
    // A host restored from an older copy counts fewer. That says nothing.
    uses.ask();
    assert!(!uses.opened(2));
}

#[test]
fn an_attestation_is_for_one_command_and_one_answer_about_presence() {
    let mut keys = TestKeys::default();
    let key = keys.make("mina-device");
    let organization = organization();
    let client_id = ClientId::new("c-1").expect("valid");
    let command = SentCommand {
        organization: &organization,
        client_id: &client_id,
        bytes: br#"{"frame":"command"}"#,
    };
    let absent = Attestation::sign(&command, device("mdev-mina"), false, &keys, &key)
        .expect("the key is held");
    assert!(absent.holds(&command, &key, &keys));

    // The flag is signed, so nobody on the way says the person was there.
    let claimed = Attestation {
        presence: true,
        ..absent.clone()
    };
    assert!(!claimed.holds(&command, &key, &keys));
    // The same document spelled another way is another command.
    let respelled = SentCommand {
        bytes: br#"{ "frame":"command"}"#,
        ..command
    };
    assert!(!absent.holds(&respelled, &key, &keys));
    let other_id = ClientId::new("c-2").expect("valid");
    let resent = SentCommand {
        client_id: &other_id,
        ..command
    };
    assert!(!absent.holds(&resent, &key, &keys));
}

#[test]
fn a_message_verifies_from_the_owner_s_key_down() {
    let harbor = Harbor::new();
    let (member, devices) = (harbor.member("theo"), [harbor.device_of("theo", "theo")]);
    let author = Author {
        member: &member,
        devices: &devices,
        departure: None,
    };
    let parts = Parts::by("theo");
    let posted = parts.signed(
        &harbor,
        Version::posted(parts.name.device.clone()),
        "theo-device",
    );
    let trust = harbor.trust();
    assert_eq!(trust.message(&author, &parts.written(), &posted), Ok(()));

    // Whatever the host changes, the signature no longer fits.
    let changed: [fn(&mut Parts); 7] = [
        |parts| parts.body = "No.".to_string(),
        |parts| parts.mentions.clear(),
        |parts| parts.conversation = ResourceId::new("cnv-other").expect("valid"),
        |parts| parts.thread_root = None,
        |parts| parts.thread_root = Some(message_name("mina", "c-8")),
        |parts| parts.sent_at_ms += 1,
        |parts| parts.name.client_id = ClientId::new("c-2").expect("valid"),
    ];
    for (place, change) in changed.into_iter().enumerate() {
        let mut altered = parts.clone();
        change(&mut altered);
        assert_eq!(
            trust.message(&author, &altered.written(), &posted),
            Err(Unverified::Message),
            "change {place}"
        );
    }
}

#[test]
fn each_link_of_the_chain_is_signed_by_the_key_above_it() {
    let harbor = Harbor::new();
    let parts = Parts::by("theo");
    let posted = parts.signed(
        &harbor,
        Version::posted(parts.name.device.clone()),
        "theo-device",
    );
    let check = |member: &MemberCertificate, devices: &[DeviceCertificate]| {
        let author = Author {
            member,
            devices,
            departure: None,
        };
        harbor.trust().message(&author, &parts.written(), &posted)
    };
    let (member, theirs) = (harbor.member("theo"), harbor.device_of("theo", "theo"));
    assert_eq!(check(&member, std::slice::from_ref(&theirs)), Ok(()));

    // Theo did not make himself a member, and nobody is an owner beside her.
    let himself = harbor.member_as("theo", "organization.member", "theo");
    assert_eq!(
        check(&himself, std::slice::from_ref(&theirs)),
        Err(Unverified::Member)
    );
    let promoted = harbor.member_as("theo", "organization.owner", "mina");
    assert_eq!(
        check(&promoted, std::slice::from_ref(&theirs)),
        Err(Unverified::OwnerRole)
    );
    let demoted = harbor.member_as("mina", "organization.member", "mina");
    assert_eq!(harbor.trust().member(&demoted), Err(Unverified::OwnerRole));

    // Only Theo certifies Theo's devices: not a device, not even the owner.
    assert_eq!(check(&member, &[]), Err(Unverified::UnknownDevice));
    for signer in ["theo-device", "mina", "zoe"] {
        let certified = harbor.device_of("theo", signer);
        assert_eq!(
            check(&member, &[certified]),
            Err(Unverified::Device),
            "{signer}"
        );
    }
    // Zoe's certificate for her own device does not make it Theo's.
    let mut hers = harbor.device_of("theo", "zoe");
    hers.statement.principal = PrincipalId::new("prn-zoe").expect("valid");
    let hers = harbor.signed(hers.statement, "zoe");
    assert_eq!(check(&member, &[hers]), Err(Unverified::UnknownDevice));
}

#[test]
fn an_edit_is_the_author_s_own_and_counts_up_from_one() {
    let harbor = Harbor::new();
    let (member, devices) = (harbor.member("theo"), [harbor.device_of("theo", "theo")]);
    let author = Author {
        member: &member,
        devices: &devices,
        departure: None,
    };
    let trust = harbor.trust();
    let parts = Parts::by("theo");
    let edited = parts.signed(&harbor, edit("mdev-theo", 2, 2_000), "theo-device");
    assert_eq!(trust.message(&author, &parts.written(), &edited), Ok(()));

    // The host does not say which revision it is, or when it was made.
    for version in [edit("mdev-theo", 3, 2_000), edit("mdev-theo", 2, 2_001)] {
        let moved = MessageSignature {
            version,
            ..edited.clone()
        };
        assert_eq!(
            trust.message(&author, &parts.written(), &moved),
            Err(Unverified::Message)
        );
    }

    // A version that contradicts itself is signed by nobody.
    let contradictions = [
        edit("mdev-theo", 0, 2_000),
        Version {
            edited_at_ms: None,
            ..edit("mdev-theo", 1, 0)
        },
        Version::posted(device("mdev-zoe")),
    ];
    for version in contradictions {
        let refused = parts.written().sign(
            &harbor.organization,
            version.clone(),
            &harbor.keys,
            &TestKeys::public("theo-device"),
        );
        assert_eq!(refused, Err(NotSigned::Version), "{version:?}");
    }

    // Zoe cannot make Theo's message hers by editing it: not while it names
    // him, and not when it names her and still his device.
    let (zoe, hers) = (harbor.member("zoe"), [harbor.device_of("zoe", "zoe")]);
    let as_zoe = Author {
        member: &zoe,
        devices: &hers,
        departure: None,
    };
    let mut renamed = parts.clone();
    renamed.name.principal = zoe.statement.principal.clone();
    for (parts, reason) in [
        (parts, Unverified::OtherAuthor),
        (renamed, Unverified::UnknownDevice),
    ] {
        let taken = parts.signed(&harbor, edit("mdev-zoe", 1, 2_000), "zoe-device");
        let checked = trust.message(&as_zoe, &parts.written(), &taken);
        assert_eq!(checked, Err(reason));
    }
}

#[test]
fn two_people_s_devices_may_carry_one_id() {
    let harbor = Harbor::new();
    // The host gave Zoe's device the id that Theo's has.
    let mut hers = harbor.device_of("zoe", "zoe").statement;
    hers.device = device("mdev-theo");
    let devices = [harbor.signed(hers, "zoe"), harbor.device_of("theo", "theo")];
    let parts = Parts::by("theo");
    let check = |signer: &str| {
        let posted = Version::posted(parts.name.device.clone());
        let author = Author {
            member: &harbor.member("theo"),
            devices: &devices,
            departure: None,
        };
        harbor.trust().message(
            &author,
            &parts.written(),
            &parts.signed(&harbor, posted, signer),
        )
    };
    assert_eq!(check("theo-device"), Ok(()));
    assert_eq!(check("zoe-device"), Err(Unverified::Message));
}

#[test]
fn nothing_signed_after_a_person_was_gone_is_theirs() {
    let harbor = Harbor::new();
    let (member, devices) = (harbor.member("theo"), [harbor.device_of("theo", "theo")]);
    let trust = harbor.trust();
    let parts = Parts::by("theo");
    let posted = parts.signed(
        &harbor,
        Version::posted(parts.name.device.clone()),
        "theo-device",
    );
    let edited = parts.signed(&harbor, edit("mdev-theo", 1, SENT_AT_MS + 5), "theo-device");

    for (kind, signer) in [
        (DepartureKind::Removal, "mina"),
        (DepartureKind::Leave, "theo"),
    ] {
        let check = |at_ms, signature| {
            let departure = harbor.gone("theo", kind, at_ms, signer);
            let author = Author {
                member: &member,
                devices: &devices,
                departure: Some(&departure),
            };
            trust.message(&author, &parts.written(), signature)
        };
        assert_eq!(check(SENT_AT_MS, &posted), Ok(()));
        assert_eq!(
            check(SENT_AT_MS - 1, &posted),
            Err(Unverified::AfterDeparture)
        );
        // An edit counts by when it was made.
        assert_eq!(check(SENT_AT_MS + 5, &edited), Ok(()));
        assert_eq!(check(SENT_AT_MS, &edited), Err(Unverified::AfterDeparture));
    }
}

#[test]
fn only_the_owner_removes_and_only_the_person_leaves() {
    let harbor = Harbor::new();
    let trust = harbor.trust();
    let theo = harbor.member("theo").statement;
    let check =
        |departure: &Departure| trust.departure(&theo.principal, &theo.person_key, departure);
    use DepartureKind::{Leave, Removal};
    assert_eq!(check(&harbor.gone("theo", Removal, 5, "mina")), Ok(()));
    assert_eq!(check(&harbor.gone("theo", Leave, 5, "theo")), Ok(()));
    for (kind, signer) in [
        (Removal, "theo"),
        (Removal, "zoe"),
        (Leave, "mina"),
        (Leave, "theo-device"),
    ] {
        assert_eq!(
            check(&harbor.gone("theo", kind, 5, signer)),
            Err(Unverified::Departure),
            "{kind:?} signed by {signer}"
        );
    }
    // A leave is no removal, though the same key signed it.
    let mut passed_off = harbor.gone("mina", Leave, 5, "mina");
    passed_off.statement.kind = Removal;
    assert!(!passed_off.holds(&harbor.organization, &harbor.owner_key, &harbor.keys));
    // Zoe's removal does not make Theo's app drop anything.
    assert_eq!(
        check(&harbor.gone("zoe", Removal, 5, "mina")),
        Err(Unverified::Departure)
    );
}

#[test]
fn a_newer_certificate_replaces_an_older_one_and_never_the_key() {
    let harbor = Harbor::new();
    let trust = harbor.trust();
    let known = Member {
        serial: 2,
        ..harbor.member("theo").statement
    };
    let check = |next: Member| trust.renewed(&known, &harbor.signed(next, "mina"));

    assert_eq!(check(known.clone()), Ok(()));
    let renamed = Member {
        serial: 3,
        display_name: "Theo B.".to_string(),
        ..known.clone()
    };
    assert_eq!(check(renamed.clone()), Ok(()));
    let older = Member {
        serial: 1,
        ..known.clone()
    };
    assert_eq!(check(older), Err(Unverified::OlderCertificate));
    let same_serial = Member {
        serial: 2,
        ..renamed
    };
    assert_eq!(check(same_serial), Err(Unverified::Conflict));
    let another_key = Member {
        serial: 3,
        person_key: TestKeys::public("zoe"),
        ..known.clone()
    };
    assert_eq!(check(another_key), Err(Unverified::Conflict));
}

#[test]
fn a_document_reads_as_the_contract_writes_it() {
    let harbor = Harbor::new();
    let left = harbor.gone("theo", DepartureKind::Leave, 5, "theo");
    let written = serde_json::to_value(&left).expect("encodes");
    assert_eq!(
        written,
        serde_json::json!({
            "statement": "leave",
            "principal": "prn-theo",
            "personKey": TestKeys::public("theo").to_string(),
            "atMs": 5,
            "signature": left.signature.to_string(),
        })
    );
    // A field a newer build added is passed over. It is not signed, so it
    // says nothing.
    let mut newer = written.clone();
    newer["note"] = "new".into();
    let read: Departure = serde_json::from_value(newer).expect("reads");
    assert_eq!(read, left);
    // A time is never negative.
    let mut negative = written;
    negative["atMs"] = (-5).into();
    assert!(serde_json::from_value::<Departure>(negative).is_err());
}
