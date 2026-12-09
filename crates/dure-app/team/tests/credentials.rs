//! The contract of every credential, log entry and signature, from
//! `testdata/identity-v1.json`, and the contract's own worked example.

mod support;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use dure_team::conversation::{Conversation, ConversationKind, Visibility};
use dure_team::host::{self, Command, HostFacts, Reply};
use dure_team::id::{
    ClientId, DeviceId, Handle, InviteId, OrgId, PrincipalId, PrincipalKind, ResourceId,
    ResourceKind, RoleName,
};
use dure_team::identity::{
    Attestation, Broken, Change, Commitment, CommittedJoin, Content, Credential, DeviceCertificate,
    Entry, EntryHash, Gone, HostFingerprint, IdentityKeys, Introduction, InvalidEntry, Invitation,
    InviteStatement, JoinAnswer, JoinCode, Joiner, JoinerKeys, KeyUnavailable, LogEntry, LogHead,
    LoggedPerson, Malformed, Member, MemberDevice, Membership, MembershipLog, MessageName,
    MessageSignature, NotSigned, Opener, PersonRef, Place, PublicKey, Random, RootName, Seen,
    SentCommand, Session, Signature, Signed, SigningInput, Statement, Trust, Unverified, Version,
    Written,
};
use dure_team::member::{Charter, Device, Person};
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, Policy, RelationRow};
use dure_team::principal::{OrganizationKind, PrincipalFacts, Standing};
use dure_team::resource::{ResourceRef, Scope};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use serde_json::Value;
use sha2::{Digest, Sha256};
use support::keys::TestKeys;
use support::member::on_device;
use support::world::row_on;

// --- The file ---------------------------------------------------------------

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Vectors {
    organization: OrgId,
    other_organization: OrgId,
    root_key: PublicKey,
    keys: BTreeMap<String, Key>,
    signed: Vec<SignedCase>,
    hashed: Vec<HashedCase>,
    refused: Refused,
    weak_keys: WeakKeys,
    log: Vec<LogEntry>,
    chained: Vec<LogEntry>,
    entries: Vec<Offered>,
    readings: Vec<Reading>,
    messages: Vec<Served>,
    devices: Vec<DeviceCertificate>,
    hosted: Vec<Hosted>,
    removals: Vec<Proof>,
    introductions: Vec<Introduced>,
    invites: Vec<Invited>,
    answers: Vec<Answered>,
    signatures: Vec<Made>,
}

/// A command that a device sends to a host, as it travels.
#[derive(Deserialize)]
struct Sent {
    from: From,
    command: Value,
}

#[derive(Deserialize)]
struct From {
    principal: PrincipalId,
    device: DeviceId,
}

/// What a host answers to one, after it took others.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Hosted {
    case: String,
    log: EntryHash,
    /// The name of an agent's message that is there already.
    agent_starts: Option<RootName>,
    before: Vec<Sent>,
    #[serde(flatten)]
    sent: Sent,
    refused: Option<Value>,
    kept: Option<Value>,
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
    digest: String,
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
struct WeakKeys {
    refused: Vec<String>,
}

/// An entry offered to an app that holds the first `held` of the log.
#[derive(Deserialize)]
struct Offered {
    case: String,
    held: usize,
    entry: LogEntry,
    result: String,
    /// What becomes of it.
    then: String,
}

/// Logs that one app reads, one after another.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Reading {
    case: String,
    reader: PersonRef,
    logs: Vec<EntryHash>,
    /// The numbers of the last log's entries that changed something.
    took_effect: BTreeSet<u64>,
    #[serde(rename = "in")]
    people: Vec<PrincipalId>,
    owners: Vec<PrincipalId>,
}

#[derive(Deserialize)]
struct Served {
    case: String,
    log: EntryHash,
    devices: Vec<DeviceCertificate>,
    message: Message,
    signature: MessageSignature,
    result: String,
    /// Whose it is, when it verifies.
    author: Option<PersonRef>,
}

#[derive(Deserialize)]
struct Proof {
    case: String,
    /// What the app read earlier.
    before: Vec<EntryHash>,
    log: EntryHash,
    person: PersonRef,
    proof: LogEntry,
    result: bool,
}

#[derive(Deserialize)]
struct Invited {
    case: String,
    reader: PersonRef,
    before: Vec<EntryHash>,
    log: EntryHash,
    invite: InviteStatement,
    result: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Introduced {
    case: String,
    owners: Vec<LogEntry>,
    invite: InviteStatement,
    invite_key: PublicKey,
    inviter: Option<PrincipalId>,
}

#[derive(Deserialize)]
struct Answered {
    case: String,
    join: Join,
    inviter: Member,
    answer: JoinAnswer,
    result: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Join {
    invite_key: PublicKey,
    commitment: Commitment,
    #[serde(flatten)]
    joiner: Joiner,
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
    place: ServedIn,
    head: LogHead,
    thread_root: Option<RootName>,
    #[serde(flatten)]
    content: Option<Said>,
}

#[derive(Deserialize)]
struct ServedIn {
    conversation: ResourceId,
    kind: ConversationKind,
    visibility: Visibility,
    parties: Vec<PrincipalId>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Said {
    sent_at_ms: u64,
    body: String,
    mentions: Vec<PrincipalId>,
}

impl Message {
    /// The conversation it is served in, as the app has it.
    fn conversation(&self) -> Conversation {
        let place = &self.place;
        Conversation {
            id: place.conversation.clone(),
            kind: place.kind,
            visibility: place.visibility,
            name: None,
            parties: place.parties.clone().try_into().ok(),
            last_seq: 0,
            purged_through: 0,
        }
    }

    fn written<'a>(&'a self, conversation: &'a Conversation) -> Written<'a> {
        Written {
            name: &self.name,
            place: Place::of(conversation).expect("the file has no other place"),
            head: self.head,
            thread_root: self.thread_root.as_ref(),
            content: self.content.as_ref().map(|said| Content {
                sent_at_ms: said.sent_at_ms,
                body: &said.body,
                mentions: &said.mentions,
            }),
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

    /// The log of an app that has read `held` entries.
    fn log(&self, held: usize, keys: &FileKeys) -> MembershipLog {
        let mut log = MembershipLog::default();
        log.extend(&self.organization, &self.root_key, keys, &self.log[..held])
            .expect("the log holds");
        log
    }

    /// The log whose newest entry has this hash, from its first entry on. The
    /// file has every entry once, and each names the one before it.
    fn entries_to(&self, newest: &EntryHash) -> Vec<&LogEntry> {
        let mut entries = Vec::new();
        let mut hash = *newest;
        while hash != LogHead::START.hash {
            let mut known = self.log.iter().chain(&self.chained);
            let entry = known
                .find(|entry| entry.hash(&self.organization) == Some(hash))
                .expect("the file has the entry");
            entries.push(entry);
            hash = entry.statement.prev;
        }
        entries.reverse();
        entries
    }

    /// The log of the app of `reader`, which read the logs `before` it first.
    /// What it has seen is kept as a document between two readings.
    fn read_by(
        &self,
        reader: &PersonRef,
        before: &[EntryHash],
        last: &EntryHash,
        keys: &FileKeys,
    ) -> MembershipLog {
        let (mut seen, mut log) = (Seen::default(), MembershipLog::default());
        for newest in before.iter().chain([last]) {
            let kept = serde_json::to_value(&seen).expect("encodes");
            log = MembershipLog::read_by(reader.person_key, read(&kept));
            log.extend(
                &self.organization,
                &self.root_key,
                keys,
                self.entries_to(newest),
            )
            .expect("every log here holds");
            assert_eq!(&log.head().hash, newest);
            seen = log.seen().clone();
        }
        log
    }

    fn trust<'a>(&'a self, log: &'a MembershipLog, keys: &'a FileKeys) -> Trust<'a> {
        Trust {
            organization: &self.organization,
            root_key: &self.root_key,
            log,
            keys,
        }
    }
}

fn read<T: DeserializeOwned>(value: &Value) -> T {
    serde_json::from_value(value.clone()).unwrap_or_else(|error| panic!("{error}: {value}"))
}

fn field<T: DeserializeOwned>(fields: &Value, name: &str) -> T {
    read(&fields[name])
}

/// 32 bytes the documents never carry themselves, written as a hash is.
fn bytes(fields: &Value, name: &str) -> [u8; 32] {
    *field::<Commitment>(fields, name).as_bytes()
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
    let opens = |opener| {
        let session = Session {
            organization: organization.clone(),
            host: HostFingerprint::new(bytes(fields, "host")),
            exported: bytes(fields, "exported"),
        };
        Credential { opener, signature }.opens(&session, key, keys)
    };
    fn document<T: DeserializeOwned>(fields: &Value, signature: Signature) -> Signed<T> {
        Signed {
            statement: read(fields),
            signature,
        }
    }
    match label {
        "dure-team-dk1:1" => opens(Opener::Device(field(fields, "device"))),
        "dure-team-inv1:1" => opens(Opener::Invite(field(fields, "invite"))),
        "dure-team-member:1" | "dure-team-removal:1" | "dure-team-leave:1" => {
            document::<Entry>(fields, signature).holds(organization, key, keys)
        }
        "dure-team-device:1" => {
            document::<MemberDevice>(fields, signature).holds(organization, key, keys)
        }
        "dure-team-invite:1" => {
            document::<Invitation>(fields, signature).holds(organization, key, keys)
        }
        "dure-team-join:1" => document::<Joiner>(fields, signature).holds(organization, key, keys),
        "dure-team-join-answer:1" => {
            // The inviter and the device are as they should be, so only what
            // the device signed is in question.
            let mut by = TestKeys::default();
            let inviter = member("mina", by.make("mina"), "organization.owner");
            let device = MemberDevice {
                principal: inviter.principal.clone(),
                device: DeviceId::new("mdev-mina1").expect("valid"),
                device_key: *key,
                device_kind: read(&"desktop".into()),
                keystore_class: read(&"os_bound".into()),
            };
            let device = Signed::sign(device, organization, &by, &inviter.person_key);
            let join: Join = read(fields);
            let answer = JoinAnswer {
                by: inviter.principal.clone(),
                device: device.expect("the key is held"),
                random: field(fields, "random"),
                signature,
            };
            answer.holds(&join.committed(), &inviter, organization, &Both(keys, &by))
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
        "dure-team-message:1" | "dure-team-edit:1" | "dure-team-delete:1" => {
            let message: Message = read(fields);
            let version: Version = read(fields);
            message
                .written(&message.conversation())
                .signing_input(organization, &version)
                .is_some_and(|input| keys.verify(key, &input, &signature))
        }
        other => panic!("no check for {other}"),
    }
}

/// The keys of the file, and some that a test made.
struct Both<'a>(&'a dyn IdentityKeys, &'a TestKeys);

impl IdentityKeys for Both<'_> {
    fn verify(&self, key: &PublicKey, input: &SigningInput, signature: &Signature) -> bool {
        self.0.verify(key, input, signature) || self.1.verify(key, input, signature)
    }

    fn sign(&self, _: &PublicKey, _: &SigningInput) -> Result<Signature, KeyUnavailable> {
        Err(KeyUnavailable)
    }
}

impl Join {
    fn committed(&self) -> CommittedJoin<'_> {
        CommittedJoin {
            invite_key: &self.invite_key,
            commitment: &self.commitment,
            joiner: &self.joiner,
        }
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
    assert_eq!(labels.len(), 13, "{labels:?}");
}

#[test]
fn each_hash_covers_every_field_of_its_label() {
    let vectors = Vectors::load();
    let joiner = |fields: &Value| JoinerKeys {
        invite_key: field(fields, "inviteKey"),
        person_key: field(fields, "personKey"),
        device_key: field(fields, "deviceKey"),
        random: field(fields, "random"),
    };
    let hash = |label: &str, organization: &OrgId, fields: &Value| match label {
        "dure-team-join-commit:1" => Some(joiner(fields).commitment().to_string()),
        "dure-team-join-code:1" => {
            let code = JoinCode::of(
                &HostFingerprint::new(bytes(fields, "host")),
                organization,
                &field(fields, "rootKey"),
                &joiner(fields),
                &field::<Random>(fields, "ownerRandom"),
            );
            Some(code.to_string())
        }
        "dure-team-log-entry:1" => {
            let hash = read::<LogEntry>(fields).hash(organization);
            hash.map(|hash| hash.to_string())
        }
        other => panic!("no check for {other}"),
    };

    for HashedCase { case, digest, code } in &vectors.hashed {
        let expected = Some(code.clone().unwrap_or_else(|| digest.clone()));
        let of = |organization: &OrgId, fields: &Value| hash(&case.label, organization, fields);
        assert_eq!(of(&vectors.organization, &case.fields), expected);
        if case.label != "dure-team-join-commit:1" {
            // The commitment covers an invite key, which is one organization's.
            assert_ne!(of(&vectors.other_organization, &case.fields), expected);
        }
        for (what, fields) in variations(case) {
            assert_ne!(of(&vectors.organization, &fields), expected, "{what}");
        }
    }
    assert_eq!(vectors.hashed.len(), 3);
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
    // Under these anyone can sign, so no document, record or link has one.
    assert_eq!(vectors.weak_keys.refused.len(), 16);
    for key in &vectors.weak_keys.refused {
        assert_eq!(PublicKey::parse(key), Err(Malformed::WeakKey), "{key}");
        let bytes = *Commitment::parse(key).expect("well spelled").as_bytes();
        assert_eq!(
            PublicKey::from_bytes(bytes),
            Err(Malformed::WeakKey),
            "{key}"
        );
        let decoded: Result<PublicKey, _> = serde_json::from_value(key.as_str().into());
        assert!(decoded.is_err(), "{key}");
        // And no document gives one: an invite's, a device's or a person's.
        let with = |mut document: Value, name: &str| {
            document[name] = key.as_str().into();
            document
        };
        let invite = serde_json::to_value(&vectors.introductions[0].invite).expect("encodes");
        assert!(serde_json::from_value::<InviteStatement>(with(invite, "key")).is_err());
        let device = serde_json::to_value(&vectors.messages[0].devices[0]).expect("encodes");
        assert!(serde_json::from_value::<DeviceCertificate>(with(device, "deviceKey")).is_err());
        let entry = serde_json::to_value(&vectors.log[2]).expect("encodes");
        let entry: LogEntry = read(&with(entry, "personKey"));
        assert_eq!(entry.statement.change, Change::Unknown);
    }
    // A malformed one is still no pairing token.
    assert!(Credential::claims("dk1.nonsense"));
    assert!(!Credential::claims("dGhpcyBpcyBhIHBhaXJpbmcgdG9rZW4"));
}

// --- What an app finds ------------------------------------------------------------

/// What the file calls a result: the name of its variant, in lowercase words.
fn result_name<E: std::fmt::Debug>(checked: Result<(), E>) -> String {
    let Err(reason) = checked else {
        return "verified".to_string();
    };
    let reason = format!("{reason:?}");
    let variant = reason.split(' ').next().expect("a name");
    let mut name = String::new();
    for character in variant.chars() {
        if character.is_uppercase() && !name.is_empty() {
            name.push('_');
        }
        name.extend(character.to_lowercase());
    }
    name
}

#[test]
fn a_log_is_read_from_its_first_entry_and_each_rule_refuses_its_own() {
    let vectors = Vectors::load();
    let keys = vectors.file_keys();
    let whole = vectors.log(vectors.log.len(), &keys);
    assert_eq!(whole.head().seq, 7);
    let is_in = |name: &str| {
        let person = whole.person(&principal(name)).expect("the log had them");
        person.is_in()
    };
    assert!(is_in("prn-mina") && !is_in("prn-ada") && !is_in("prn-theo") && !is_in("prn-zoe"));
    assert_eq!(whole.people().count(), 4);

    let mut found = BTreeSet::new();
    for case in &vectors.entries {
        let before = vectors.log(case.held, &keys);
        let checked = vectors.trust(&before, &keys).next_entry(&case.entry);
        let (result, then) = match checked {
            Ok(_) => (result_name(Ok::<_, Broken>(())), "takes_effect"),
            Err(InvalidEntry::Broken(Broken::Held)) => (result_name(Err(Broken::Held)), "held"),
            Err(InvalidEntry::Broken(broken)) => (result_name(Err(broken)), "ends"),
            Err(InvalidEntry::NoAuthority(missing)) => (result_name(Err(missing)), "passed_over"),
        };
        assert_eq!(result, case.result, "{}", case.case);
        assert_eq!(then, case.then, "{}", case.case);
        match checked {
            Err(InvalidEntry::Broken(Broken::OutOfOrder { newest })) => {
                assert_eq!(newest, before.head().seq, "{}", case.case);
            }
            Err(InvalidEntry::Broken(Broken::OtherHistory { ours })) => {
                assert_eq!(before.hash_at(ours.seq), Some(ours.hash), "{}", case.case);
                assert_eq!(ours.seq + 1, case.entry.statement.seq, "{}", case.case);
            }
            _ => {}
        }

        // An app that reads it goes on past an entry without authority, and
        // stops before one that does not hold.
        let mut log = before.clone();
        let extended = log.extend(
            &vectors.organization,
            &vectors.root_key,
            &keys,
            [&case.entry],
        );
        assert_eq!(extended.is_err(), then == "ends", "{}", case.case);
        let goes_on = matches!(then, "takes_effect" | "passed_over");
        let next = before.head().seq + u64::from(goes_on);
        assert_eq!(log.head().seq, next, "{}", case.case);
        let people = |log: &MembershipLog| -> Vec<PrincipalId> {
            let is_in = log.people().filter(|person| person.is_in());
            is_in
                .map(|person| person.member.principal.clone())
                .collect()
        };
        let changed = people(&log) != people(&before);
        assert_eq!(changed, then == "takes_effect", "{}", case.case);
        found.insert(result);
    }
    assert_eq!(found.len(), 13, "every result has a case: {found:?}");
}

#[test]
fn what_an_app_has_seen_stays_true_whatever_log_it_reads_later() {
    let vectors = Vectors::load();
    let keys = vectors.file_keys();
    for case in &vectors.readings {
        let (last, before) = case.logs.split_last().expect("it reads something");
        let log = vectors.read_by(&case.reader, before, last, &keys);
        // An owner's app lets nobody in with an id or a key that any of them
        // named.
        let nobody = PersonRef {
            principal: principal("prn-nobody"),
            person_key: TestKeys::public("nobody"),
        };
        assert!(!log.seen().named(&nobody), "{}", case.case);
        assert!(!log.seen().names(&nobody.principal), "{}", case.case);
        for entry in case.logs.iter().flat_map(|log| vectors.entries_to(log)) {
            let Change::Member { member, .. } = &entry.statement.change else {
                continue;
            };
            let same_id = PersonRef {
                principal: member.principal.clone(),
                ..nobody.clone()
            };
            let same_key = PersonRef {
                person_key: member.person_key,
                ..nobody.clone()
            };
            assert!(log.seen().named(&same_id), "{}", case.case);
            assert!(log.seen().named(&same_key), "{}", case.case);
            // By id alone, whatever key.
            assert!(log.seen().names(&member.principal), "{}", case.case);
        }
        let numbers = |person: &LoggedPerson| [person.came, person.gone.map(Gone::seq)];
        let took_effect: BTreeSet<u64> = log.people().flat_map(numbers).flatten().collect();
        assert_eq!(took_effect, case.took_effect, "{}", case.case);
        let trust = vectors.trust(&log, &keys);
        let is_in = |person: &&LoggedPerson| trust.is_in(&person.member.principal);
        let names = |people: Vec<&LoggedPerson>| -> Vec<PrincipalId> {
            let names = people.iter().map(|person| person.member.principal.clone());
            names.collect()
        };
        let people: Vec<&LoggedPerson> = log.people().filter(is_in).collect();
        assert_eq!(names(people.clone()), case.people, "{}", case.case);
        let owners = people.into_iter().filter(|person| person.member.is_owner());
        assert_eq!(names(owners.collect()), case.owners, "{}", case.case);
    }
}

#[test]
fn a_message_is_checked_from_the_root_key_down() {
    let vectors = Vectors::load();
    let keys = vectors.file_keys();
    let mut found = BTreeSet::new();
    for case in &vectors.messages {
        let mut log = MembershipLog::default();
        log.extend(
            &vectors.organization,
            &vectors.root_key,
            &keys,
            vectors.entries_to(&case.log),
        )
        .expect("the log holds");
        let conversation = case.message.conversation();
        let checked: Result<PersonRef, Unverified> = vectors.trust(&log, &keys).message(
            &case.devices,
            &case.message.written(&conversation),
            &case.signature,
        );
        assert_eq!(checked.clone().ok(), case.author, "{}", case.case);
        let result = result_name(checked.map(|_| ()));
        assert_eq!(result, case.result, "{}", case.case);
        found.insert(result);
    }
    assert_eq!(found.len(), 9, "every result has a case: {found:?}");
}

/// The host of the file's organization, with the log that ends with `newest`.
/// Everyone it ever had was in both conversations.
fn host_of(vectors: &Vectors, newest: &EntryHash) -> MemoryHost {
    let organization = &vectors.organization;
    let mut host = MemoryHost::empty(organization.clone()).with_keys(Arc::new(vectors.file_keys()));
    host.apply(vec![host::Change::Found(Charter {
        name: "Harbor".to_string(),
        kind: OrganizationKind::Team,
        root: principal("prn-mina"),
    })]);
    let [general, direct] = [
        ("cnv-general", None),
        ("cnv-dm-7", Some(["prn-mina", "prn-theo"])),
    ]
    .map(|(id, parties)| Conversation {
        id: ResourceId::new(id).expect("an id"),
        kind: parties.map_or(ConversationKind::Channel, |_| ConversationKind::Dm),
        visibility: parties.map_or(Visibility::Open, |_| Visibility::Private),
        name: parties.is_none().then(|| "general".to_string()),
        parties: parties.map(|two| two.map(principal)),
        last_seq: 0,
        purged_through: 0,
    });
    let places = [general.id.clone(), direct.id.clone()];
    host.apply(vec![
        host::Change::PutConversation(general),
        host::Change::PutConversation(direct),
    ]);
    for entry in vectors.entries_to(newest) {
        let hash = entry.hash(organization).expect("a known change");
        if let Change::Member { member, .. } = &entry.statement.change {
            host.apply(vec![on_record(organization, member)]);
            let theirs = vectors.devices.iter();
            let theirs = theirs.filter(|it| it.statement.principal == member.principal);
            host.apply(theirs.map(certified).collect());
            let on = ResourceRef::new(
                Scope::Organization(organization.clone()),
                ResourceKind::new("organization").expect("a kind"),
                ResourceId::of_organization(organization),
            );
            let role = RelationRow {
                object: on,
                role: member.role.clone(),
                ..row_on(
                    &format!("r-{}", member.principal),
                    &member.principal,
                    "conversation.member",
                    "cnv-general",
                )
            };
            host.policy_facts().add_row(role);
            for place in &places {
                let id = format!("r-{}-{place}", member.principal);
                let row = row_on(
                    &id,
                    &member.principal,
                    "conversation.member",
                    place.as_str(),
                );
                host.policy_facts().add_row(row);
            }
        }
        let entry = Box::new(entry.clone());
        host.apply(vec![host::Change::Record { entry, hash }]);
    }
    host
}

/// A message that nobody signed, the first in the channel.
fn agent_message(name: &RootName) -> host::Change {
    let message = serde_json::json!({
        "id": "msg-agent",
        "conversation": "cnv-general",
        "seq": 1,
        "author": name.principal,
        "onBehalfOf": [],
        "body": "May I?",
        "mentions": [],
        "clientId": name.client_id,
        "createdAtMs": 0,
    });
    host::Change::AppendMessage(read(&message))
}

fn on_record(organization: &OrgId, member: &Member) -> host::Change {
    host::Change::AddPerson {
        facts: PrincipalFacts {
            scope: Scope::Organization(organization.clone()),
            kind: PrincipalKind::new(PrincipalKind::PERSON).expect("a kind"),
            standing: Standing::Pending,
            owner: None,
            expires_at_ms: None,
        },
        person: Box::new(Person {
            id: member.principal.clone(),
            key: member.person_key,
            handle: member.handle.clone(),
            display_name: member.display_name.clone(),
            role: member.role.clone(),
            came: None,
            gone: None,
            join: None,
        }),
    }
}

fn certified(certificate: &DeviceCertificate) -> host::Change {
    let device = certificate.statement.clone();
    host::Change::AddDevice(Device {
        id: device.device,
        principal: device.principal,
        key: device.device_key,
        kind: device.device_kind,
        keystore: device.keystore_class,
        added_at_ms: 0,
        uses: 0,
        certificate: Some(certificate.clone()),
    })
}

/// What people's devices send, with signatures that Ed25519 made: a host takes
/// it, keeps the signature as it came, or says what is wrong with it.
#[test]
fn a_host_takes_what_its_author_signed_and_nothing_else() {
    let vectors = Vectors::load();
    let policy = Policy::v1();
    let mut refusals = BTreeSet::new();
    for case in &vectors.hosted {
        let mut host = host_of(&vectors, &case.log);
        if let Some(agents) = &case.agent_starts {
            host.apply(vec![agent_message(agents)]);
        }
        let mut sends = |sent: &Sent| {
            let caller = on_device(&sent.from.principal, &sent.from.device, Attested::No);
            let command: Command = read(&sent.command);
            // It is written as the contract has it, whoever writes it.
            let written = serde_json::to_value(&command).expect("encodes");
            if sent.command.get("signature").is_some() {
                assert_eq!(written, sent.command, "{}", case.case);
            }
            host.run(&policy, &caller, &command)
        };
        for earlier in &case.before {
            sends(earlier).unwrap_or_else(|no| panic!("{}: {no:?}", case.case));
        }
        let answer = sends(&case.sent);
        let refused = answer.as_ref().err().map(|refusal| {
            let refusal = serde_json::to_value(refusal).expect("encodes");
            refusals.insert(refusal["refused"].to_string());
            refusal
        });
        assert_eq!(refused, case.refused, "{}", case.case);
        let Some(kept) = &case.kept else {
            continue;
        };
        let seq = match answer {
            Ok(Reply::Posted { seq, .. }) => seq,
            _ => case.sent.command["seq"].as_u64().expect("a message"),
        };
        let place: ResourceId = read(&case.sent.command["conversation"]);
        let message = host.message(&place, seq).expect("the message");
        let served = serde_json::to_value(message).expect("encodes");
        for part in ["device", "sentAtMs", "log", "signature"] {
            assert_eq!(served.get(part), kept.get(part), "{}: {part}", case.case);
        }
    }
    assert_eq!(refusals.len(), 5, "each refusal has a case: {refusals:?}");
}

#[test]
fn an_app_drops_its_keys_only_when_an_owner_took_its_person_out() {
    let vectors = Vectors::load();
    let keys = vectors.file_keys();
    for case in &vectors.removals {
        let log = vectors.read_by(&case.person, &case.before, &case.log, &keys);
        let trust = vectors.trust(&log, &keys);
        let removed =
            trust.was_removed(&case.person) || trust.proves_removal(&case.person, &case.proof);
        assert_eq!(removed, case.result, "{}", case.case);
    }
}

#[test]
fn a_joiner_knows_the_inviter_from_the_root_key_and_their_answer_from_the_inviter() {
    let vectors = Vectors::load();
    let keys = vectors.file_keys();
    for case in &vectors.introductions {
        let introduction = Introduction {
            owners: &case.owners,
            invite: &case.invite,
        };
        let inviter = introduction.inviter(
            &vectors.organization,
            &vectors.root_key,
            &case.invite_key,
            &keys,
        );
        let inviter = inviter.map(|member| member.principal.clone());
        assert_eq!(inviter, case.inviter, "{}", case.case);
    }
    for case in &vectors.answers {
        let held = case.answer.holds(
            &case.join.committed(),
            &case.inviter,
            &vectors.organization,
            &keys,
        );
        assert_eq!(held, case.result, "{}", case.case);
    }
}

#[test]
fn only_an_owner_who_is_in_makes_an_invite() {
    let vectors = Vectors::load();
    let keys = vectors.file_keys();
    for case in &vectors.invites {
        let log = vectors.read_by(&case.reader, &case.before, &case.log, &keys);
        let made = vectors.trust(&log, &keys).invite(&case.invite);
        assert_eq!(made, case.result, "{}", case.case);
    }
}

#[test]
fn a_document_is_written_as_the_contract_has_it() {
    let file: Value =
        serde_json::from_str(include_str!("../testdata/identity-v1.json")).expect("reads");
    let vectors = Vectors::load();
    assert_eq!(
        serde_json::to_value(&vectors.log).expect("encodes"),
        file["log"]
    );
    for (case, written) in vectors
        .messages
        .iter()
        .zip(file["messages"].as_array().expect("cases"))
    {
        let signature = serde_json::to_value(&case.signature).expect("encodes");
        assert_eq!(signature, written["signature"], "{}", case.case);
    }
    let answer = &vectors.answers[0].answer;
    assert_eq!(
        serde_json::to_value(answer).expect("encodes"),
        file["answers"][0]["answer"]
    );

    // A field a newer build added is not signed, so it says nothing. What
    // cannot be read, such as a negative time, ends the log there and not the
    // reading of the page.
    let leave = &file["log"][4];
    let mut newer = leave.clone();
    newer["note"] = "new".into();
    assert_eq!(read::<LogEntry>(&newer), vectors.log[4]);
    let mut negative = leave.clone();
    negative["atMs"] = (-5).into();
    assert_eq!(
        read::<LogEntry>(&negative).statement.change,
        Change::Unknown
    );
}

// --- What a file cannot say --------------------------------------------------------

#[test]
fn a_joiner_s_device_is_the_one_they_asked_with() {
    let mut keys = TestKeys::default();
    let (invite_key, person_key) = (keys.make("invite"), keys.make("theo"));
    let joiner = Joiner {
        principal: principal("prn-theo"),
        device: DeviceId::new("mdev-theo1").expect("valid"),
        person_key,
        device_key: TestKeys::public("theo-device"),
        display_name: "Theo".to_string(),
        device_kind: read(&"desktop".into()),
        keystore_class: read(&"os_unbound".into()),
    };
    let request = Signed::sign(joiner.clone(), &organization(), &keys, &invite_key);
    let request = request.expect("the key is held");
    let certified = |device: MemberDevice, signer| {
        let certificate = Signed::sign(device, &organization(), &keys, signer);
        let certificate = certificate.expect("the key is held");
        request.holds_with(&certificate, &organization(), &invite_key, &keys)
    };
    assert!(certified(joiner.device(), &person_key));
    assert!(!certified(joiner.device(), &invite_key));
    // Nobody asks without the invite's key, though the device is right.
    let device = Signed::sign(joiner.device(), &organization(), &keys, &person_key);
    let device = device.expect("the key is held");
    let forged = Signed::sign(joiner.clone(), &organization(), &keys, &person_key);
    let forged = forged.expect("the key is held");
    assert!(!forged.holds_with(&device, &organization(), &invite_key, &keys));
    // A stronger keystore than they asked with is another device.
    let stronger = MemberDevice {
        keystore_class: read(&"os_bound".into()),
        ..joiner.device()
    };
    assert!(!certified(stronger, &person_key));
}

#[test]
fn an_owner_s_app_gets_the_code_s_inputs_only_from_what_opens_the_commitment() {
    let vectors = Vectors::load();
    let join = &vectors.answers[0].join;
    let random = field::<Random>(&vectors.hashed[0].case.fields, "random");
    let opened = join.committed().open(random).expect("the joiner's random");
    assert_eq!(opened.person_key, join.joiner.person_key);
    assert_eq!(opened.commitment(), join.commitment);
    assert_eq!(join.committed().open(Random::new([0x12; 32])), None);
    assert!(!format!("{opened:?}").contains(&random.to_string()));
}

#[test]
fn what_has_no_form_is_not_signed() {
    let mut keys = TestKeys::default();
    let key = keys.make("theo-device");
    let name = message_name("prn-theo", "mdev-theo1", "c-1");
    let general = ResourceId::new("cnv-general").expect("valid");
    let said = Content {
        sent_at_ms: 1,
        body: "Yes.",
        mentions: &[],
    };
    let sign = |by: &str, revision, edited_at_ms, deleted_at_ms, content| {
        let version = Version {
            by: DeviceId::new(by).expect("valid"),
            revision,
            edited_at_ms,
            deleted_at_ms,
        };
        let written = Written {
            name: &name,
            place: Place::Channel {
                conversation: &general,
                visibility: Visibility::Open,
            },
            head: LogHead::START,
            thread_root: None,
            content,
        };
        let signed = written.sign(&organization(), version, &keys, &key);
        signed.map(|_| ())
    };
    let said = Some(said);
    assert_eq!(sign("mdev-theo1", 0, None, None, said), Ok(()));
    assert_eq!(sign("mdev-theo1", 1, Some(2), None, said), Ok(()));
    assert_eq!(sign("mdev-theo1", 1, None, Some(2), None), Ok(()));
    for contradiction in [
        sign("mdev-theo1", 0, Some(2), None, said),
        sign("mdev-theo1", 0, None, None, None),
        sign("mdev-theo1", 0, None, Some(2), None),
        // Only the device that posted a message signed it as it was posted.
        sign("mdev-theo2", 0, None, None, said),
        sign("mdev-theo1", 1, None, None, said),
        sign("mdev-theo1", 1, Some(2), None, None),
        sign("mdev-theo1", 1, None, Some(2), said),
        sign("mdev-theo1", 1, Some(2), Some(2), None),
    ] {
        assert_eq!(contradiction, Err(NotSigned::NoForm));
    }

    let unknown = Entry {
        seq: 1,
        prev: LogHead::START.hash,
        change: Change::Unknown,
    };
    assert_eq!(
        Signed::sign(unknown, &organization(), &keys, &key),
        Err(NotSigned::NoForm)
    );
}

#[test]
fn a_conversation_that_contradicts_itself_is_no_place() {
    let conversation = |kind, visibility, parties: Option<[&str; 2]>| Conversation {
        id: ResourceId::new("cnv-1").expect("valid"),
        kind,
        visibility,
        name: None,
        parties: parties.map(|parties| parties.map(principal)),
        last_seq: 0,
        purged_through: 0,
    };
    use ConversationKind::{Channel, Dm, Unknown};
    use Visibility::{Open, Private};
    let pair = Some(["prn-mina", "prn-theo"]);
    for place in [
        conversation(Channel, Open, None),
        conversation(Channel, Private, None),
        conversation(Dm, Private, pair),
    ] {
        assert!(Place::of(&place).is_some(), "{place:?}");
    }
    for none in [
        conversation(Channel, Private, pair),
        conversation(Dm, Open, pair),
        conversation(Dm, Private, None),
        conversation(Unknown, Private, None),
    ] {
        assert_eq!(Place::of(&none), None, "{none:?}");
    }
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

// --- The worked example ---------------------------------------------------------------

fn organization() -> OrgId {
    OrgId::new("org-harbor").expect("valid")
}

fn principal(id: &str) -> PrincipalId {
    PrincipalId::new(id).expect("valid")
}

fn message_name(person: &str, device: &str, client_id: &str) -> MessageName {
    MessageName {
        principal: principal(person),
        device: DeviceId::new(device).expect("valid"),
        client_id: ClientId::new(client_id).expect("valid"),
    }
}

fn member(name: &str, person_key: PublicKey, role: &str) -> Member {
    Member {
        principal: principal(&format!("prn-{name}")),
        person_key,
        role: RoleName::new(role).expect("valid"),
        handle: Handle::new(name).expect("valid"),
        display_name: format!("{}{}", name[..1].to_uppercase(), &name[1..]),
    }
}

/// Section 13 of the contract, whose author computed it without this code.
#[test]
fn the_bytes_are_those_of_the_contract_s_worked_example() {
    let key = |text: &str| PublicKey::parse(text).expect("a key");
    let root_key = key("d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a");
    let joiner = JoinerKeys {
        invite_key: key("ec172b93ad5e563bf4932c70e1245034c35467ef2efd4d64ebf819683467e2bf"),
        person_key: key("3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c"),
        device_key: key("fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025"),
        random: Random::new([0x11; 32]),
    };
    assert_eq!(
        joiner.commitment().to_string(),
        "070983c862dcdb070e59c05611b5b636b5cc5db2a931732f6e57fe7fce91e2f4"
    );
    let host = HostFingerprint::new(Sha256::digest("example host certificate").into());
    let owner_random = Random::new([0x22; 32]);
    let code = JoinCode::of(&host, &organization(), &root_key, &joiner, &owner_random);
    assert_eq!(code.to_string(), "195113");

    let entry: LogEntry = Signed {
        statement: Entry {
            seq: 1,
            prev: LogHead::START.hash,
            change: Change::Member {
                by: principal("prn-mina"),
                member: member("mina", root_key, "organization.owner"),
            },
        },
        signature: Signature::parse(
            "0705d4fe3160173e980bd2d939c505e044730634ae7ffa802ce5616319bdab7a\
             f73cddcbc8749f118ba59ae84d313a85468d0aac8024a115a6513f0e06a0070c",
        )
        .expect("a signature"),
    };
    let input = entry.statement.signing_input(&organization());
    let input = input.expect("a certificate has a form");
    assert_eq!(input.as_bytes().len(), 182);
    assert_eq!(
        hex(&Sha256::digest(input.as_bytes())),
        "8ef989d7ceede1008852995f6b3c7dc86f5c872b658d709beff19254f8d7c232"
    );
    let hash = entry.hash(&organization()).expect("and a hash");
    assert_eq!(
        hash.to_string(),
        "6b5e3787535cd4c050fd8c8334b686d53131301cd304a44e3ee68a3830308300"
    );

    let second: LogEntry = Signed {
        statement: Entry {
            seq: 2,
            prev: hash,
            change: Change::Member {
                by: principal("prn-mina"),
                member: member("theo", joiner.person_key, "organization.member"),
            },
        },
        signature: Signature::parse(
            "45bc40b59f33f6afa2671ff3b5b82b7123d2cc50b458535b4074169448848549\
             01c5cf635ba72cd8d125d7c26db4ad76229b8182a03352ae2f74a80067ca3500",
        )
        .expect("a signature"),
    };
    let hash = second.hash(&organization()).expect("a hash");
    assert_eq!(
        hash.to_string(),
        "1b512e16e58201d7bf8841ca05e9767d4041f94a54c4347f260549dcc0a07332"
    );

    let posted = message_name("prn-theo", "mdev-theo1", "c-0001");
    let root = RootName::from(message_name("prn-mina", "mdev-mina1", "c-0042"));
    let conversation = |id: &str| ResourceId::new(id).expect("valid");
    let (general, direct) = (conversation("cnv-general"), conversation("cnv-dm-7"));
    let channel = Place::Channel {
        conversation: &general,
        visibility: Visibility::Open,
    };
    let dm = Place::Dm {
        conversation: &direct,
        parties: &[principal("prn-theo"), principal("prn-mina")],
    };
    let cases: [(Place<'_>, Option<&RootName>, &[&str], &str); 4] = [
        (
            channel,
            None,
            &["prn-mina", "prn-ada"],
            "603e79f4a0a1fb4586e939236cedd6407ce5f422780ccdb4cf997fd93a7ad093",
        ),
        (
            channel,
            Some(&root),
            &[],
            "17d6fcc235c7395ca505fabc32ffee75c13ca578c47ce7c87695f193648a886e",
        ),
        (
            channel,
            None,
            &["prn-b", "prn-ab", "prn-b"],
            "d20eb9572ec45cd4b6c18e7347b0f3b39476f61eeb790ccbab076044a4faca84",
        ),
        (
            dm,
            None,
            &[],
            "44ef0d530bf179cb49cf227c231527a6deebd7f132834ba7d652e1296bc6009e",
        ),
    ];
    for (place, thread_root, mentions, expected) in cases {
        let mentions: Vec<PrincipalId> = mentions.iter().copied().map(principal).collect();
        let written = Written {
            name: &posted,
            place,
            head: LogHead { seq: 2, hash },
            thread_root,
            content: Some(Content {
                sent_at_ms: 1_796_700_000_000,
                body: "Shipping at 3.\nOK?",
                mentions: &mentions,
            }),
        };
        let version = Version::posted(posted.device.clone());
        let input = written.signing_input(&organization(), &version);
        let input = input.expect("a message as it was posted");
        assert_eq!(hex(&Sha256::digest(input.as_bytes())), expected);
    }
}
