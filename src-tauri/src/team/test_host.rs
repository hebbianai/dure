//! A host of the tests' own, and a member device of one organization, for
//! the tests of the device client and the watch.

use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use dure_hub_client::team::{TeamHost, WatchFrame};
use dure_hub_client::HubClientError;
use dure_hub_protocol::team::SessionValue;
use dure_team::id::{DeviceId, OrgId, PrincipalId};
use serde_json::{json, Value};

use dure_team::conversation::{Conversation, ConversationKind, Message, SignedAs, Visibility};
use dure_team::host::{Answer, Listed, Logged, MembersPage, MessagePage, Refusal};
use dure_team::id::{ClientId, DeviceKind, Handle, ResourceId, RoleName};
use dure_team::identity::{
    Change, Content, Departed, Entry, LogEntry, LogHead, Member as Certified, MemberDevice,
    MessageName, Place, PublicKey, RootName, Signed, Version, Written,
};

use super::client::{Called, Calls, DeviceClient, Signer, Watching};
use super::join_record::Invites;
use super::keys::OrganizationKeys;
use super::keystore::{test_file_store, Class};
use super::record::{Host, Joined, Kept, Organizations, Progress};

pub(super) const PIN_DIGEST: [u8; 32] = [7; 32];

/// What the test's host does on one call.
pub(super) struct Step<E = Vec<u8>> {
    /// Whether the hub client asks for the hello's token: once the TLS
    /// session is up, and not when the host was never reached.
    pub(super) signs: bool,
    pub(super) opened: Option<Vec<u8>>,
    pub(super) ended: Result<E, HubClientError>,
}

/// What a watch stream gives, frame by frame. Once they are all read, it
/// waits for nothing and is lost.
pub(super) type Stream = Vec<Result<WatchFrame, HubClientError>>;

/// What the test's host saw of one call.
#[derive(Debug)]
pub(super) struct Seen {
    pub(super) exported: SessionValue,
    pub(super) token: String,
    /// The count the record held when the hello went out.
    pub(super) saved: Value,
    pub(super) client_id: Option<String>,
    pub(super) frames: Vec<Vec<u8>>,
}

/// A host of the test's own: it answers each call as its script says and
/// keeps what it was sent. Like the hub client, it reports a frame out of
/// place as a protocol error, and it sends nothing when no token came.
#[derive(Clone)]
pub(super) struct TestHost {
    /// Whether its watch streams can be closed from another thread.
    closers: Arc<AtomicBool>,
    script: Arc<Mutex<VecDeque<Step>>>,
    watches: Arc<Mutex<VecDeque<Step<Stream>>>>,
    seen: Arc<Mutex<Vec<Seen>>>,
    organizations: Organizations,
    /// Every entry of the log it served, as served, by number: a reading that
    /// asks again from before what a page begins with gets them too, as a
    /// host that has them would serve them.
    served: Arc<Mutex<BTreeMap<u64, Value>>>,
}

impl TestHost {
    pub(super) fn new(
        organizations: &Organizations,
        script: impl IntoIterator<Item = Step>,
    ) -> Self {
        Self {
            closers: Arc::new(AtomicBool::new(true)),
            script: Arc::new(Mutex::new(script.into_iter().collect())),
            watches: Arc::new(Mutex::new(VecDeque::new())),
            seen: Arc::new(Mutex::new(Vec::new())),
            organizations: organizations.clone(),
            served: Arc::default(),
        }
    }

    /// `step`'s page of the log, or entries of a `revoked`, as a host that
    /// has every entry this one served would answer `query`: entries asked
    /// again from before the page begins come first, those its first entry
    /// follows from, or all of them up to the newest when it has none. An
    /// answer made with [`exactly`] goes as it is.
    fn overlapping(&self, mut step: Step, host: &TeamHost, query: &[u8]) -> Step {
        let (bytes, refused) = match &step.ended {
            Ok(bytes) => (bytes.clone(), false),
            Err(HubClientError::Refused(bytes)) => (bytes.clone(), true),
            Err(_) => return step,
        };
        let Ok(mut framed) = serde_json::from_slice::<Value>(&bytes) else {
            return step;
        };
        let written = |framed: Value| match refused {
            false => Ok(frame(framed)),
            true => Err(HubClientError::Refused(frame(framed))),
        };
        if framed
            .as_object_mut()
            .and_then(|framed| framed.remove("test_exact"))
            .is_some()
        {
            step.ended = written(framed);
            return step;
        }
        let asked: Result<dure_team::frame::ToHost<dure_team::host::Query>, _> =
            serde_json::from_slice(query);
        let Ok(dure_team::frame::ToHost::Query {
            document: dure_team::host::Query::Members { after, .. },
            ..
        }) = asked
        else {
            return step;
        };
        // A page's entries come with their certificates; a refusal's alone.
        let pointer = match refused {
            false => "/document/with/entries",
            true if framed["document"]["refused"] == "revoked" => "/document/why/entries",
            true => return step,
        };
        // A refusal without entries has none written.
        let entries = match framed.pointer(pointer).and_then(Value::as_array) {
            Some(entries) => entries.clone(),
            None if refused => Vec::new(),
            None => return step,
        };
        let logged = |item: &Value| match refused {
            false => item.clone(),
            true => json!({ "entry": item }),
        };
        let read =
            |logged: &Value| serde_json::from_value::<LogEntry>(logged["entry"].clone()).ok();
        // Only a page's entries are the host's log as it serves it.
        let mut served = self.served.lock().unwrap();
        for item in entries.iter().filter(|_| !refused) {
            if let Some(entry) = read(item) {
                served.insert(entry.statement.seq, item.clone());
            }
        }
        let first = entries.first().map(logged).as_ref().and_then(read);
        let before = first.as_ref().map_or(u64::MAX, |first| first.statement.seq);
        let mut again: Vec<Value> = match after + 1 < before {
            true => served
                .range(after + 1..before)
                .map(|(_, logged)| logged.clone())
                .collect(),
            false => Vec::new(),
        };
        // Only what the first entry follows from.
        if let (Some(first), Some(last)) = (&first, again.last().and_then(read)) {
            let follows = last.statement.seq + 1 == first.statement.seq
                && last.hash(&OrgId::new(host.organization_id.as_str()).unwrap())
                    == Some(first.statement.prev);
            if !follows {
                again.clear();
            }
        }
        drop(served);
        if !again.is_empty() {
            let mut all: Vec<Value> = again
                .into_iter()
                .map(|logged| match refused {
                    false => logged,
                    true => logged["entry"].clone(),
                })
                .collect();
            all.extend(entries);
            match refused {
                false => framed["document"]["with"]["entries"] = Value::Array(all),
                true => framed["document"]["why"]["entries"] = Value::Array(all),
            }
        }
        step.ended = written(framed);
        step
    }

    pub(super) fn then(&self, step: Step) {
        self.script.lock().unwrap().push_back(step);
    }

    /// Its watch streams cannot be closed from another thread.
    pub(super) fn without_closers(&self) {
        self.closers.store(false, Ordering::SeqCst);
    }

    /// What the next watch gets.
    pub(super) fn then_watch(&self, step: Step<Stream>) {
        self.watches.lock().unwrap().push_back(step);
    }

    pub(super) fn seen(&self) -> Vec<Seen> {
        std::mem::take(&mut *self.seen.lock().unwrap())
    }

    fn answer<E>(
        &self,
        step: Option<Step<E>>,
        host: &TeamHost,
        sign: Signer<'_>,
        client_id: Option<&str>,
        frames: &[&[u8]],
    ) -> Called<E> {
        let step = step.expect("a step for every call");
        if step.signs {
            let exported = [host.organization_id.len() as u8; 32];
            let token = match sign(&exported) {
                Ok(token) => token,
                Err(text) => {
                    return Called {
                        opened: None,
                        ended: Err(HubClientError::NotSigned(text)),
                    }
                }
            };
            let organization = OrgId::new(host.organization_id.as_str()).unwrap();
            // An organization's record, or a join's that its host named.
            let progress = match self.organizations.find(&organization).unwrap() {
                Some(kept) => kept.joined().progress.clone(),
                None => {
                    let joinings = self.organizations.joinings().unwrap();
                    let joining = joinings
                        .iter()
                        .find(|record| record.joining().organization == organization)
                        .expect("a record");
                    joining.joining().progress.clone()
                }
            };
            self.seen.lock().unwrap().push(Seen {
                exported,
                token,
                saved: serde_json::to_value(progress.uses).unwrap(),
                client_id: client_id.map(str::to_owned),
                frames: frames.iter().map(|frame| frame.to_vec()).collect(),
            });
        }
        Called {
            opened: step.opened,
            ended: step.ended,
        }
    }
}

impl TestHost {
    fn next(&self) -> Option<Step> {
        self.script.lock().unwrap().pop_front()
    }
}

impl Calls for TestHost {
    fn query(&self, host: &TeamHost, sign: Signer<'_>, query: &[u8]) -> Called {
        let step = self.next().map(|step| self.overlapping(step, host, query));
        self.answer(step, host, sign, None, &[query])
    }

    fn command(
        &self,
        host: &TeamHost,
        client_id: &str,
        sign: Signer<'_>,
        command: &[u8],
        attestation: &[u8],
    ) -> Called {
        self.answer(
            self.next(),
            host,
            sign,
            Some(client_id),
            &[command, attestation],
        )
    }

    fn watch(&self, host: &TeamHost, sign: Signer<'_>, watch: &[u8]) -> Called<Box<dyn Watching>> {
        let step = self.watches.lock().unwrap().pop_front();
        let called = self.answer(step, host, sign, None, &[watch]);
        Called {
            opened: called.opened,
            ended: called.ended.map(|frames| {
                Box::new(TestStream {
                    frames: frames.into(),
                    closed: Arc::default(),
                    closable: self.closers.load(Ordering::SeqCst),
                }) as Box<dyn Watching>
            }),
        }
    }
}

/// A watch stream that gives its frames in order, then is lost.
struct TestStream {
    frames: VecDeque<Result<WatchFrame, HubClientError>>,
    closed: Arc<AtomicBool>,
    closable: bool,
}

impl Watching for TestStream {
    fn next_frame(&mut self) -> Result<WatchFrame, HubClientError> {
        if self.closed.load(Ordering::SeqCst) {
            return Err(HubClientError::ConnectionLost);
        }
        self.frames
            .pop_front()
            .unwrap_or(Err(HubClientError::ConnectionLost))
    }

    fn closer(&self) -> Option<Box<dyn FnOnce() + Send>> {
        if !self.closable {
            return None;
        }
        let closed = Arc::clone(&self.closed);
        Some(Box::new(move || closed.store(true, Ordering::SeqCst)))
    }
}

/// `answer` exactly as it is written: the host serves nothing again with it.
pub(super) fn exactly(mut answer: Value) -> Value {
    answer["test_exact"] = json!(true);
    answer
}

pub(super) fn frame(value: Value) -> Vec<u8> {
    serde_json::to_vec(&value).unwrap()
}

pub(super) fn open(uses: u64) -> Option<Vec<u8>> {
    Some(frame(json!({ "frame": "open", "uses": uses })))
}

pub(super) fn opens(uses: u64, ended: Value) -> Step {
    Step {
        signs: true,
        opened: open(uses),
        ended: Ok(frame(ended)),
    }
}

pub(super) fn answers(uses: u64) -> Step {
    opens(
        uses,
        json!({ "frame": "answer", "document": { "answer": uses } }),
    )
}

pub(super) fn lost() -> Step {
    Step {
        signs: true,
        opened: None,
        ended: Err(HubClientError::ConnectionLost),
    }
}

pub(super) fn unreachable() -> Step {
    Step {
        signs: false,
        opened: None,
        ended: Err(HubClientError::Unreachable("no route".into())),
    }
}

/// A call that went nowhere with `error`, no hello sent.
pub(super) fn failing(error: HubClientError) -> Step {
    Step {
        signs: false,
        opened: None,
        ended: Err(error),
    }
}

pub(super) fn out_of_place() -> HubClientError {
    HubClientError::Protocol("the host sent something else".into())
}

/// An organization this device joined, with keys of its own.
pub(super) struct Member {
    _home: tempfile::TempDir,
    pub(super) organizations: Organizations,
    pub(super) keys: OrganizationKeys,
    pub(super) kept: Kept,
}

pub(super) fn member() -> Member {
    member_under(|keys| *keys.person())
}

/// A member of an organization whose root key `root` gives from the keys
/// made for this device: its own person key when it founded it.
pub(super) fn member_under(
    root: impl FnOnce(&OrganizationKeys) -> dure_team::identity::PublicKey,
) -> Member {
    let (home, keystore) = test_file_store();
    let organizations = Organizations::new(home.path(), keystore.clone());
    let keys = OrganizationKeys::generate(&keystore).unwrap();
    let pin = base64::engine::general_purpose::STANDARD_NO_PAD.encode(PIN_DIGEST);
    let kept = organizations
        .add(Joined {
            organization: OrgId::new("org-harbor").unwrap(),
            name: "Harbor".into(),
            host: Host {
                relay_endpoint: "relay.example:443".into(),
                server_id: "server-1".into(),
                fingerprint: format!("SHA256:{pin}"),
            },
            root_key: root(&keys),
            principal: PrincipalId::new("prn-theo").unwrap(),
            device: DeviceId::new("mdev-theo1").unwrap(),
            person_key: *keys.person(),
            device_key: *keys.device(),
            keystore_class: Class::File.name(),
            invites: Invites::default(),
            progress: Progress::default(),
        })
        .unwrap();
    Member {
        _home: home,
        organizations,
        keys,
        kept,
    }
}

pub(super) fn client(member: &Member, host: &TestHost) -> DeviceClient {
    DeviceClient::with_calls(member.organizations.clone(), Box::new(host.clone()))
}

/// The records' directory, made read-only: the next save fails before it
/// stages anything. None where this account writes there all the same.
#[cfg(unix)]
pub(super) fn saves_fail(member: &Member) -> Option<impl Drop + '_> {
    use std::os::unix::fs::PermissionsExt;

    struct Writable<'a>(&'a std::path::Path);
    impl Drop for Writable<'_> {
        fn drop(&mut self) {
            let _ = std::fs::set_permissions(self.0, std::fs::Permissions::from_mode(0o700));
        }
    }

    let directory = member.organizations.directory();
    std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o500)).unwrap();
    let writable = Writable(directory);
    let probe = directory.join("probe");
    if std::fs::write(&probe, b"").is_ok() {
        let _ = std::fs::remove_file(&probe);
        return None;
    }
    Some(writable)
}

/// An organization an owner founded and let this device's person into, and
/// the log that says so.
pub(super) struct Organization {
    pub(super) member: Member,
    /// The owner's keys, which sign the log. Kept with their keystore.
    pub(super) owner: (tempfile::TempDir, OrganizationKeys),
    pub(super) log: Vec<LogEntry>,
}

pub(super) const OWNER: &str = "prn-ada";
pub(super) const THEO: &str = "prn-theo";

pub(super) fn principal(id: &str) -> PrincipalId {
    PrincipalId::new(id).unwrap()
}

impl Organization {
    pub(super) fn new() -> Self {
        Self::with_theo_as("organization.member")
    }

    /// One where Theo, this device's person, holds `role`.
    pub(super) fn with_theo_as(role: &str) -> Self {
        let (home, keystore) = test_file_store();
        let owner = OrganizationKeys::generate(&keystore).unwrap();
        let root = *owner.person();
        let member = member_under(|_| root);
        let mut organization = Self {
            member,
            owner: (home, owner),
            log: Vec::new(),
        };
        organization.certify(OWNER, root, "organization.owner", "ada");
        let theo = *organization.member.keys.person();
        organization.certify(THEO, theo, role, "theo");
        organization
    }

    pub(super) fn id(&self) -> &OrgId {
        &self.member.kept.joined().organization
    }

    pub(super) fn head(&self) -> LogHead {
        self.log.last().map_or(LogHead::START, |entry| LogHead {
            seq: entry.statement.seq,
            hash: entry.hash(self.id()).unwrap(),
        })
    }

    /// The next entry after the log, as the owner signs it.
    pub(super) fn next(&self, change: Change) -> LogEntry {
        self.signed_by(&self.owner.1, *self.owner.1.person(), self.head(), change)
    }

    pub(super) fn signed_by(
        &self,
        keys: &OrganizationKeys,
        key: PublicKey,
        head: LogHead,
        change: Change,
    ) -> LogEntry {
        let entry = Entry {
            seq: head.seq + 1,
            prev: head.hash,
            change,
        };
        Signed::sign(entry, self.id(), keys, &key).unwrap()
    }

    pub(super) fn certify(&mut self, id: &str, key: PublicKey, role: &str, handle: &str) {
        let entry = self.next(Change::Member {
            by: principal(OWNER),
            member: Certified {
                principal: principal(id),
                person_key: key,
                role: RoleName::new(role).unwrap(),
                handle: Handle::new(handle).unwrap(),
                display_name: handle.to_owned(),
            },
        });
        self.log.push(entry);
    }

    pub(super) fn removal_of(&self, id: &str, key: PublicKey) -> Change {
        Change::Removal {
            by: principal(OWNER),
            departed: Departed {
                principal: principal(id),
                person_key: key,
                at_ms: 1,
            },
        }
    }

    pub(super) fn theo(&self) -> PublicKey {
        *self.member.keys.person()
    }
}

pub(super) fn page(entries: &[LogEntry]) -> Value {
    page_of(entries, false)
}

/// A page of the log, with more after it when `more`.
pub(super) fn page_of(entries: &[LogEntry], more: bool) -> Value {
    let page = MembersPage {
        entries: entries
            .iter()
            .map(|entry| Logged {
                entry: entry.clone(),
                device: None,
            })
            .collect(),
        superseded: Vec::new(),
        more,
    };
    json!({ "frame": "answer", "document": serde_json::to_value(Answer::Members(page)).unwrap() })
}

pub(super) fn revoked(proof: LogEntry, entries: Vec<LogEntry>) -> Value {
    let refusal = Refusal::Revoked {
        proof: Box::new(proof),
        entries,
    };
    json!({ "frame": "refused", "document": serde_json::to_value(refusal).unwrap() })
}

pub(super) fn refused(uses: u64, refusal: Value) -> Step {
    Step {
        signs: true,
        opened: open(uses),
        ended: Err(dure_hub_client::HubClientError::Refused(frame(refusal))),
    }
}

// --- messages ---------------------------------------------------------

pub(super) fn conversation(kind: ConversationKind) -> Conversation {
    let (visibility, parties) = match kind {
        ConversationKind::Dm => (
            Visibility::Private,
            Some([
                PrincipalId::new(OWNER).unwrap(),
                PrincipalId::new(THEO).unwrap(),
            ]),
        ),
        _ => (Visibility::Open, None),
    };
    Conversation {
        id: ResourceId::new("general").unwrap(),
        kind,
        visibility,
        name: Some("general".into()),
        parties,
        last_seq: 10,
        purged_through: 0,
    }
}

/// The log as the host serves it, with the certificate of Theo's device
/// beside his own entry.
pub(super) fn page_with_device(organization: &Organization, entries: &[LogEntry]) -> Value {
    let joined = organization.member.kept.joined();
    let certificate = Signed::sign(
        MemberDevice {
            principal: joined.principal.clone(),
            device: joined.device.clone(),
            device_key: joined.device_key,
            device_kind: DeviceKind::new(DeviceKind::DESKTOP).unwrap(),
            keystore_class: joined.keystore_class.clone(),
        },
        organization.id(),
        &organization.member.keys,
        organization.member.keys.person(),
    )
    .unwrap();
    let page = MembersPage {
        entries: entries
            .iter()
            .map(|entry| Logged {
                entry: entry.clone(),
                device: (entry.statement.seq == 2).then(|| certificate.clone()),
            })
            .collect(),
        superseded: Vec::new(),
        more: false,
    };
    json!({ "frame": "answer", "document": serde_json::to_value(Answer::Members(page)).unwrap() })
}

/// A message Theo's device signed, in `conversation` at log `head`.
pub(super) fn signed(
    organization: &Organization,
    conversation: &Conversation,
    head: LogHead,
    seq: u64,
    body: &str,
    root: Option<&Message>,
) -> Message {
    let joined = organization.member.kept.joined();
    let client_id = ClientId::new(format!("c-{seq}")).unwrap();
    let name = MessageName {
        principal: joined.principal.clone(),
        device: joined.device.clone(),
        client_id: client_id.clone(),
    };
    let root_name = root.map(RootName::of);
    let written = Written {
        name: &name,
        place: Place::of(conversation).unwrap(),
        head,
        thread_root: root_name.as_ref(),
        content: Some(Content {
            sent_at_ms: 1_000,
            body,
            mentions: &[],
        }),
    };
    let signature = written
        .sign(
            organization.id(),
            Version::posted(joined.device.clone()),
            &organization.member.keys,
            &joined.device_key,
        )
        .unwrap();
    Message {
        id: ResourceId::new(format!("m-{seq}")).unwrap(),
        conversation: conversation.id.clone(),
        seq,
        thread_root: root.map(|root| root.seq),
        author: joined.principal.clone(),
        on_behalf_of: Vec::new(),
        body: body.into(),
        mentions: Vec::new(),
        client_id,
        created_at_ms: 0,
        edited_at_ms: None,
        deleted_at_ms: None,
        replies: 0,
        not_delivered: Vec::new(),
        reactions: Vec::new(),
        attachments: Vec::new(),
        ask: None,
        answers: None,
        replaces: None,
        choices: Vec::new(),
        replaced_by: None,
        device: Some(joined.device.clone()),
        sent_at_ms: Some(1_000),
        signed: Some(SignedAs {
            log: head,
            signature,
        }),
    }
}

/// A client that followed the organization's log, Theo's device certificate
/// with it.
pub(super) fn following(organization: &Organization) -> (TestHost, DeviceClient) {
    let host = TestHost::new(
        &organization.member.organizations,
        [opens(1, page_with_device(organization, &organization.log))],
    );
    let client = client(&organization.member, &host);
    client.follow(&organization.member.kept).unwrap();
    (host, client)
}

/// A message an agent posted through its owner's backend: nobody signs it.
pub(super) fn agents(conversation: &Conversation, seq: u64, body: &str) -> Message {
    let mut message = signed(
        &Organization::new(),
        conversation,
        LogHead::START,
        seq,
        body,
        None,
    );
    message.author = PrincipalId::new("prn-agent-scout").unwrap();
    message.client_id = ClientId::new(format!("a-{seq}")).unwrap();
    message.device = None;
    message.sent_at_ms = None;
    message.signed = None;
    message
}

/// The host's answer `document`, as a call ends with it.
pub(super) fn answered(document: Answer) -> Value {
    json!({ "frame": "answer", "document": serde_json::to_value(document).unwrap() })
}

pub(super) fn listing(conversations: &[&Conversation]) -> Value {
    listing_on(conversations, None)
}

/// `conversation` in conflict, as the host tells of it.
pub(super) fn told_as(conversation: &Conversation) -> super::reading::Conflicting {
    super::reading::Conflicting {
        id: conversation.id.clone(),
        told: Some(conversation.clone()),
    }
}

/// A page of the conversations listed, with `next` where the host says more
/// follow.
pub(super) fn listing_on(conversations: &[&Conversation], next: Option<ResourceId>) -> Value {
    answered(Answer::Conversations {
        items: conversations
            .iter()
            .map(|conversation| Listed {
                conversation: (*conversation).clone(),
                last_read_seq: 0,
                unread: 0,
                mentions: 0,
                notifications: None,
                retention: None,
            })
            .collect(),
        next,
        valid_until_ms: None,
    })
}

pub(super) fn messages_page(messages: Vec<Message>) -> Value {
    answered(Answer::Messages(MessagePage {
        messages,
        receipts: Vec::new(),
        agent_deliveries: Vec::new(),
        progress: None,
        more: true,
        following: None,
    }))
}

/// A client that followed the log and was listed `general`.
pub(super) fn listed(
    organization: &Organization,
    general: &Conversation,
) -> (TestHost, DeviceClient) {
    let (host, client) = following(organization);
    host.then(opens(2, listing(&[general])));
    client
        .conversations(&organization.member.kept, None, 50)
        .unwrap();
    (host, client)
}
