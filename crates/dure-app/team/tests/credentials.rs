//! The contract of every credential, certificate and signature, from
//! `testdata/identity-v1.json`, and what a file cannot say about them.

mod support;

use std::collections::{BTreeMap, BTreeSet};

use dure_team::id::{ClientId, DeviceId, InviteId, OrgId, PrincipalId, ResourceId};
use dure_team::identity::{
    Attestation, Author, Commitment, Credential, Departed, Departure, DepartureKind,
    DeviceCertificate, HostFingerprint, IdentityKeys, Invitation, JoinCode, Joiner, JoinerKeys,
    KeyUnavailable, Member, MemberCertificate, MemberDevice, MessageName, MessageSignature,
    NotSigned, Opener, PublicKey, Random, SentCommand, Session, Signature, Signed, SigningInput,
    Statement, Trust, Unverified, Version, Written,
};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use support::keys::TestKeys;

// --- The file ---------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    organization: OrgId,
    other_organization: OrgId,
    keys: BTreeMap<String, Key>,
    signed: Vec<SignedCase>,
    hashed: Vec<HashedCase>,
    refused: Refused,
    chain: Vec<ChainCase>,
    renewals: Vec<Renewal>,
    owners: Vec<Offered>,
    signatures: Vec<Made>,
}

#[derive(Deserialize)]
struct Key {
    public: PublicKey,
}

/// What one label covers, for one set of fields.
#[derive(Deserialize)]
struct Case {
    case: String,
    label: String,
    fields: Value,
    /// For each field, other values it might have had.
    changed: BTreeMap<String, Vec<Value>>,
}

#[derive(Deserialize)]
struct SignedCase {
    #[serde(flatten)]
    case: Case,
    #[serde(flatten)]
    made: Made,
    relabelled: Relabelled,
    token: Option<String>,
}

#[derive(Deserialize)]
struct HashedCase {
    #[serde(flatten)]
    case: Case,
    digest: Commitment,
    code: Option<String>,
}

/// The signer's signature on the same fields under another label.
#[derive(Deserialize)]
struct Relabelled {
    input: String,
    signature: Signature,
}

#[derive(Deserialize)]
struct Refused {
    keys: Vec<String>,
    tokens: Vec<String>,
}

#[derive(Deserialize)]
struct ChainCase {
    case: String,
    member: MemberCertificate,
    devices: Vec<DeviceCertificate>,
    departure: Option<Departure>,
    message: Message,
    signature: MessageSignature,
    result: String,
}

#[derive(Deserialize)]
struct Renewal {
    case: String,
    known: MemberCertificate,
    next: MemberCertificate,
    result: String,
}

/// A certificate that a host says is the owner's.
#[derive(Deserialize)]
struct Offered {
    case: String,
    certificate: MemberCertificate,
    result: String,
}

#[derive(Deserialize)]
struct Made {
    by: String,
    input: String,
    signature: Signature,
}

/// A message as a document carries it, as far as its author signed it.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Message {
    #[serde(flatten)]
    name: MessageName,
    conversation: ResourceId,
    thread_root: Option<MessageName>,
    sent_at_ms: u64,
    body: String,
    mentions: Vec<PrincipalId>,
}

impl Message {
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
}

/// The signatures of the file, by the key that made them and the bytes it
/// signed. This crate has no cryptography, so a signature holds when the
/// file says that this key made it over these bytes. That the file is right
/// is checked with Ed25519 in `scripts/team-identity-vectors.test.mjs`.
struct FileKeys(BTreeMap<(PublicKey, String), Signature>);

impl IdentityKeys for FileKeys {
    fn verify(&self, key: &PublicKey, input: &SigningInput, signature: &Signature) -> bool {
        self.sign(key, input).as_ref() == Ok(signature)
    }

    fn sign(&self, key: &PublicKey, input: &SigningInput) -> Result<Signature, KeyUnavailable> {
        let made = self.0.get(&(*key, hex(input.as_bytes())));
        made.copied().ok_or(KeyUnavailable)
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Vectors {
    fn load() -> Self {
        serde_json::from_str(include_str!("../testdata/identity-v1.json")).expect("reads")
    }

    fn key(&self, name: &str) -> PublicKey {
        self.keys[name].public
    }

    fn file_keys(&self) -> FileKeys {
        let mut made = BTreeMap::new();
        let mut add = |by: &str, input: &str, signature| {
            made.insert((self.key(by), input.to_string()), signature);
        };
        for Made {
            by,
            input,
            signature,
        } in &self.signatures
        {
            add(by, input, *signature);
        }
        for SignedCase {
            made, relabelled, ..
        } in &self.signed
        {
            add(&made.by, &made.input, made.signature);
            add(&made.by, &relabelled.input, relabelled.signature);
        }
        FileKeys(made)
    }
}

fn read<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error}: {value}"))
}

fn field<T: DeserializeOwned>(fields: &Value, name: &str) -> T {
    read(&fields[name])
}

/// 32 bytes the documents never carry themselves, written as a key is.
fn bytes(fields: &Value, name: &str) -> [u8; 32] {
    *field::<PublicKey>(fields, name).as_bytes()
}

// --- One check for each label ---------------------------------------------------

/// Whether `signature` is `key`'s for what `label` covers of these fields.
fn holds(
    label: &str,
    organization: &OrgId,
    fields: &Value,
    signature: Signature,
    key: &PublicKey,
    keys: &dyn IdentityKeys,
) -> bool {
    fn document<T: Statement + DeserializeOwned>(
        fields: &Value,
        signature: Signature,
    ) -> Signed<T> {
        Signed {
            statement: read(fields),
            signature,
        }
    }
    let opens = |opener| {
        let session = Session {
            organization: organization.clone(),
            host: HostFingerprint::new(bytes(fields, "host")),
            exported: bytes(fields, "exported"),
        };
        Credential { opener, signature }.opens(&session, key, keys)
    };
    match label {
        "dure-team-dk1:1" => opens(Opener::Device(field(fields, "device"))),
        "dure-team-inv1:1" => opens(Opener::Invite(field(fields, "invite"))),
        "dure-team-member:1" => {
            document::<Member>(fields, signature).holds(organization, key, keys)
        }
        "dure-team-device:1" => {
            document::<MemberDevice>(fields, signature).holds(organization, key, keys)
        }
        "dure-team-invite:1" => {
            document::<Invitation>(fields, signature).holds(organization, key, keys)
        }
        "dure-team-join:1" => document::<Joiner>(fields, signature).holds(organization, key, keys),
        "dure-team-removal:1" | "dure-team-leave:1" => {
            document::<Departed>(fields, signature).holds(organization, key, keys)
        }
        "dure-team-attest:1" => {
            let sent: String = field(fields, "command");
            let command = SentCommand {
                organization,
                client_id: &field(fields, "clientId"),
                bytes: sent.as_bytes(),
            };
            let attestation = Attestation {
                device: field(fields, "device"),
                presence: field(fields, "presence"),
                signature,
            };
            attestation.holds(&command, key, keys)
        }
        "dure-team-message:1" | "dure-team-edit:1" => {
            let message: Message = read(fields);
            message
                .written()
                .signing_input(organization, &read::<Version>(fields))
                .is_some_and(|input| keys.verify(key, &input, &signature))
        }
        other => panic!("no check for {other}"),
    }
}

/// Each way the file says these fields might have been otherwise. Every
/// field has one, so none is left out of what is signed.
fn variations(case: &Case) -> Vec<(String, Value)> {
    let fields = case.fields.as_object().expect("fields");
    let named: BTreeSet<&String> = fields.keys().collect();
    assert_eq!(named, case.changed.keys().collect(), "{}", case.case);
    let mut variations = Vec::new();
    for (name, values) in &case.changed {
        assert!(!values.is_empty(), "{}: {name}", case.case);
        for value in values {
            let mut fields = case.fields.clone();
            assert_ne!(&fields[name], value, "{}: {name}", case.case);
            fields[name] = value.clone();
            variations.push((format!("{}: {name} = {value}", case.case), fields));
        }
    }
    variations
}

#[test]
fn each_signature_covers_every_field_of_its_label_and_nothing_else_holds() {
    let vectors = Vectors::load();
    let (keys, organization) = (vectors.file_keys(), &vectors.organization);
    let mut labels = BTreeSet::new();

    for SignedCase {
        case,
        made,
        relabelled,
        ..
    } in &vectors.signed
    {
        labels.insert(case.label.as_str());
        let name = &case.case;
        let key = vectors.key(&made.by);
        let check = |organization: &OrgId, fields: &Value, signature, key: &PublicKey| {
            holds(&case.label, organization, fields, signature, key, &keys)
        };
        assert!(
            check(organization, &case.fields, made.signature, &key),
            "{name}"
        );
        let elsewhere = &vectors.other_organization;
        assert!(
            !check(elsewhere, &case.fields, made.signature, &key),
            "{name}"
        );
        let other_label = relabelled.signature;
        assert!(
            !check(organization, &case.fields, other_label, &key),
            "{name}"
        );
        for (what, fields) in variations(case) {
            assert!(
                !check(organization, &fields, made.signature, &key),
                "{what}"
            );
        }
        // A person's key never stands in for a device's, nor the reverse.
        for (other, Key { public }) in &vectors.keys {
            let held = check(organization, &case.fields, made.signature, public);
            assert_eq!(held, *other == made.by, "{name} under {other}");
        }
    }
    assert_eq!(labels.len(), 11, "{labels:?}");
}

#[test]
fn a_join_s_hashes_cover_every_field() {
    let vectors = Vectors::load();
    let joiner = |fields: &Value| JoinerKeys {
        invite: field(fields, "invite"),
        person_key: field(fields, "personKey"),
        device_key: field(fields, "deviceKey"),
        random: field(fields, "random"),
    };
    let code = |organization: &OrgId, fields: &Value| {
        JoinCode::of(
            &HostFingerprint::new(bytes(fields, "host")),
            organization,
            &field(fields, "ownerKey"),
            &joiner(fields),
            &field::<Random>(fields, "hostRandom"),
        )
    };

    for HashedCase {
        case,
        digest,
        code: digits,
    } in &vectors.hashed
    {
        match case.label.as_str() {
            "dure-team-join-commit:1" => {
                assert_eq!(&joiner(&case.fields).commitment(), digest);
                for (what, fields) in variations(case) {
                    assert_ne!(&joiner(&fields).commitment(), digest, "{what}");
                }
            }
            "dure-team-join-code:1" => {
                let expected = code(&vectors.organization, &case.fields);
                assert_eq!(Some(expected.to_string()), *digits);
                assert_ne!(code(&vectors.other_organization, &case.fields), expected);
                for (what, fields) in variations(case) {
                    assert_ne!(code(&vectors.organization, &fields), expected, "{what}");
                }
            }
            other => panic!("no check for {other}"),
        }
    }
    assert_eq!(vectors.hashed.len(), 2);
}

#[test]
fn a_credential_s_text_reads_back_and_has_one_spelling() {
    let vectors = Vectors::load();
    let mut read_back = 0;
    for SignedCase {
        case, made, token, ..
    } in &vectors.signed
    {
        let Some(token) = token else { continue };
        assert!(Credential::claims(token));
        let credential = Credential::parse(token).expect("reads");
        assert_eq!(credential.signature, made.signature);
        assert_eq!(&credential.to_string(), token);
        let opener = match &case.label[..] {
            "dure-team-dk1:1" => Opener::Device(field(&case.fields, "device")),
            _ => Opener::Invite(field(&case.fields, "invite")),
        };
        assert_eq!(credential.opener, opener);
        read_back += 1;
    }
    assert_eq!(read_back, 2);

    for token in &vectors.refused.tokens {
        assert!(Credential::parse(token).is_err(), "{token}");
    }
    for key in &vectors.refused.keys {
        assert!(PublicKey::parse(key).is_err(), "{key:?}");
        let decoded: Result<PublicKey, _> = serde_json::from_value(key.as_str().into());
        assert!(decoded.is_err(), "{key:?}");
    }
    // A malformed one is still no pairing token.
    assert!(Credential::claims("dk1.nonsense"));
    assert!(!Credential::claims("dGhpcyBpcyBhIHBhaXJpbmcgdG9rZW4"));
}

/// What the file calls each result.
fn result_name(checked: Result<(), Unverified>) -> &'static str {
    match checked {
        Ok(()) => "verified",
        Err(Unverified::Member) => "member",
        Err(Unverified::OwnerRole) => "owner_role",
        Err(Unverified::NotTheOwner) => "not_the_owner",
        Err(Unverified::OtherAuthor) => "other_author",
        Err(Unverified::Departure) => "departure",
        Err(Unverified::UnknownDevice) => "unknown_device",
        Err(Unverified::Device) => "device",
        Err(Unverified::Version) => "version",
        Err(Unverified::Message) => "message",
        Err(Unverified::AfterDeparture) => "after_departure",
        Err(Unverified::OlderCertificate) => "older_certificate",
        Err(Unverified::Conflict) => "conflict",
    }
}

#[test]
fn a_message_is_checked_from_the_owner_s_key_down() {
    let vectors = Vectors::load();
    let (keys, owner_key) = (vectors.file_keys(), vectors.key("mina"));
    let trust = Trust {
        organization: &vectors.organization,
        owner_key: &owner_key,
        keys: &keys,
    };
    let mut found = BTreeSet::new();

    for case in &vectors.chain {
        let author = Author {
            member: &case.member,
            devices: &case.devices,
            departure: case.departure.as_ref(),
        };
        let checked = trust.message(&author, &case.message.written(), &case.signature);
        assert_eq!(result_name(checked), case.result, "{}", case.case);
        found.insert(result_name(checked));
    }
    for case in &vectors.renewals {
        assert_eq!(trust.member(&case.known), Ok(()), "{}", case.case);
        let checked = trust.renewed(&case.known.statement, &case.next);
        assert_eq!(result_name(checked), case.result, "{}", case.case);
        found.insert(result_name(checked));
    }
    for case in &vectors.owners {
        let checked = trust.owner(&case.certificate);
        assert_eq!(result_name(checked), case.result, "{}", case.case);
        found.insert(result_name(checked));
    }
    assert_eq!(found.len(), 13, "every result has a case: {found:?}");
}

// --- What a file cannot say --------------------------------------------------------

#[test]
fn an_app_drops_its_keys_only_for_a_proof_about_itself() {
    let mut keys = TestKeys::default();
    let organization = OrgId::new("org-harbor").expect("valid");
    let (owner_key, theo, zoe) = (keys.make("mina"), keys.make("theo"), keys.make("zoe"));
    let principal = |id: &str| PrincipalId::new(id).expect("valid");
    let gone = |kind, id: &str, person_key, signer| {
        let departed = Departed {
            kind,
            principal: principal(id),
            person_key,
            at_ms: 5,
        };
        Signed::sign(departed, &organization, &keys, &signer).expect("the key is held")
    };
    let trust = Trust {
        organization: &organization,
        owner_key: &owner_key,
        keys: &keys,
    };
    let check = |proof: &Departure| trust.departure(&principal("prn-theo"), &theo, proof);
    use DepartureKind::{Leave, Removal};

    assert_eq!(check(&gone(Removal, "prn-theo", theo, owner_key)), Ok(()));
    assert_eq!(check(&gone(Leave, "prn-theo", theo, theo)), Ok(()));
    for proof in [
        // The host's own word, and someone else's.
        gone(Removal, "prn-theo", theo, zoe),
        gone(Leave, "prn-theo", theo, zoe),
        // The owner did remove someone: another person, or an earlier one
        // whose id or key was the same.
        gone(Removal, "prn-zoe", zoe, owner_key),
        gone(Removal, "prn-theo", zoe, owner_key),
        gone(Removal, "prn-zoe", theo, owner_key),
    ] {
        assert_eq!(check(&proof), Err(Unverified::Departure), "{proof:?}");
    }
}

#[test]
fn a_version_that_contradicts_itself_is_not_signed() {
    let mut keys = TestKeys::default();
    let key = keys.make("theo-device");
    let organization = OrgId::new("org-harbor").expect("valid");
    let device = |id: &str| DeviceId::new(id).expect("valid");
    let name = MessageName {
        principal: PrincipalId::new("prn-theo").expect("valid"),
        device: device("mdev-theo1"),
        client_id: ClientId::new("c-1").expect("valid"),
    };
    let conversation = ResourceId::new("cnv-general").expect("valid");
    let written = Written {
        name: &name,
        conversation: &conversation,
        thread_root: None,
        sent_at_ms: 1,
        body: "Yes.",
        mentions: &[],
    };
    let sign = |by: &str, revision, edited_at_ms| {
        let version = Version {
            by: device(by),
            revision,
            edited_at_ms,
        };
        written.sign(&organization, version, &keys, &key)
    };

    assert!(sign("mdev-theo1", 0, None).is_ok());
    assert!(sign("mdev-theo1", 1, Some(2)).is_ok());
    for contradiction in [
        sign("mdev-theo1", 0, Some(2)),
        sign("mdev-theo1", 1, None),
        // Only the device that posted a message signed it as it was posted.
        sign("mdev-theo2", 0, None),
    ] {
        assert_eq!(contradiction, Err(NotSigned::Version));
    }
    let elsewhere = TestKeys::public("zoe-device");
    assert_eq!(
        written.sign(
            &organization,
            Version::posted(name.device.clone()),
            &keys,
            &elsewhere
        ),
        Err(NotSigned::Key(KeyUnavailable))
    );
}

#[test]
fn a_device_and_an_invite_with_one_id_and_one_key_do_not_open_for_each_other() {
    let mut keys = TestKeys::default();
    let key = keys.make("one key for both");
    let session = Session {
        organization: OrgId::new("org-harbor").expect("valid"),
        host: HostFingerprint::new([7; 32]),
        exported: [9; 32],
    };
    let invite = Opener::Invite(InviteId::new("mdev-theo").expect("valid"));
    let signed = Credential::sign(invite, &session, &keys, &key).expect("the key is held");
    assert!(signed.opens(&session, &key, &keys));
    let passed_off = Credential {
        opener: Opener::Device(DeviceId::new("mdev-theo").expect("valid")),
        ..signed
    };
    assert!(!passed_off.opens(&session, &key, &keys));
}

#[test]
fn a_document_passes_over_what_it_does_not_know_and_refuses_a_negative_time() {
    let vectors = Vectors::load();
    let proof = vectors
        .chain
        .iter()
        .find_map(|case| case.departure.as_ref())
        .expect("someone is gone");
    let written = serde_json::to_value(proof).expect("encodes");
    let names: Vec<&String> = written.as_object().expect("fields").keys().collect();
    assert_eq!(
        names,
        ["atMs", "personKey", "principal", "signature", "statement"]
    );
    // A field a newer build added is not signed, so it says nothing.
    let mut newer = written.clone();
    newer["note"] = "new".into();
    assert_eq!(&read::<Departure>(&newer), proof);
    let mut negative = written;
    negative["atMs"] = (-5).into();
    assert!(serde_json::from_value::<Departure>(negative).is_err());
}
