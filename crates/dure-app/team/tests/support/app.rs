//! What people's apps sign: who is let in, whose a device is, and what they
//! write. Both the core's tests and the store's use it.
//!
//! Someone's own key goes by `<principal> person`, and that of their devices
//! by `<principal> device`, unless a test says otherwise.

use dure_team::conversation::{Conversation, Message};
use dure_team::host::{Caller, Change, Command, HostFacts, SignedDelete, SignedEdit, SignedPost};
use dure_team::id::{
    DeviceId, DeviceKind, Handle, KeystoreClass, OrgId, PrincipalId, PrincipalKind, ResourceId,
    RoleName,
};
use dure_team::identity::{
    self, Content, Entry, LogHead, Member, MemberDevice, MessageName, MessageSignature, Place,
    RootName, Signed, Statement, Version, Written,
};
use dure_team::member::{Device, Person};
use dure_team::principal::{PrincipalFacts, Standing};
use dure_team::resource::Scope;

use super::keys::TestKeys;

/// Signs anything with the key that goes by `name`, as whoever holds it
/// would.
pub fn signed<T: Statement>(organization: &OrgId, name: &str, statement: T) -> Signed<T> {
    let mut keys = TestKeys::default();
    let key = keys.make(name);
    Signed::sign(statement, organization, &keys, &key).expect("a key that was just made")
}

pub fn person_key(person: &PrincipalId) -> String {
    format!("{person} person")
}

pub fn device_key(person: &PrincipalId) -> String {
    format!("{person} device")
}

/// Lets someone into a team organization by the entry after `head`, as `by`
/// signed it. Someone who lets themselves in begins the log. Says what to
/// write, and where the log then stands.
pub fn let_in(
    organization: &OrgId,
    head: LogHead,
    by: &PrincipalId,
    person: &PrincipalId,
    role: &str,
) -> (Vec<Change>, LogHead) {
    let name = person.as_str().trim_start_matches("prn-");
    let member = Member {
        principal: person.clone(),
        person_key: TestKeys::public(&person_key(person)),
        role: RoleName::new(role).expect("a role"),
        handle: Handle::new(name).expect("a handle"),
        display_name: name.to_string(),
    };
    let on_record = Change::AddPerson {
        facts: PrincipalFacts {
            scope: Scope::Organization(organization.clone()),
            kind: PrincipalKind::new(PrincipalKind::PERSON).expect("a kind"),
            standing: Standing::Active,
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
    };
    let statement = Entry {
        seq: head.seq + 1,
        prev: head.hash,
        change: identity::Change::Member {
            by: by.clone(),
            member,
        },
    };
    let seq = statement.seq;
    let entry = Box::new(signed(organization, &person_key(by), statement));
    let hash = entry.hash(organization).expect("a change this build knows");
    let record = Change::Record { entry, hash };
    (vec![on_record, record], LogHead { seq, hash })
}

/// Puts a device of someone's on record, with their word that it is theirs.
pub fn certify(
    organization: &OrgId,
    person: &PrincipalId,
    device: &DeviceId,
    class: &str,
) -> Change {
    let theirs = MemberDevice {
        principal: person.clone(),
        device: device.clone(),
        device_key: TestKeys::public(&device_key(person)),
        device_kind: DeviceKind::new(DeviceKind::DESKTOP).expect("a kind"),
        keystore_class: KeystoreClass::new(class).expect("a class"),
    };
    let certificate = signed(organization, &person_key(person), theirs.clone());
    Change::AddDevice(Device {
        id: theirs.device,
        principal: theirs.principal,
        key: theirs.device_key,
        kind: theirs.device_kind,
        keystore: theirs.keystore_class,
        added_at_ms: 0,
        uses: 0,
        certificate: Some(certificate),
    })
}

/// `command` as the app of whoever sends it signs it, with the device key that
/// goes by `key`. What an app could not sign is left as it is, and so is what
/// has a signature already: the host says what is wrong with it.
pub fn sign(
    host: &dyn HostFacts,
    organization: &OrgId,
    caller: &Caller,
    key: &str,
    command: Command,
) -> Command {
    sign_under(host.head(), host, organization, caller, key, command)
}

/// The same, by an app that holds the membership log as far as `head`.
pub fn sign_under(
    head: LogHead,
    host: &dyn HostFacts,
    organization: &OrgId,
    caller: &Caller,
    key: &str,
    mut command: Command,
) -> Command {
    let (Some(device), None) = (caller.device.clone(), &caller.acting) else {
        return command;
    };
    let app = App {
        head,
        host,
        organization,
        key,
    };
    let now_ms = caller.context.now_ms.unsigned_abs();
    match &mut command {
        Command::Post {
            conversation,
            thread,
            body,
            mentions,
            client_id,
            signed: signed @ None,
            ..
        } => {
            let name = MessageName {
                principal: caller.principal.clone(),
                device: device.clone(),
                client_id: client_id.clone(),
            };
            let root = thread.and_then(|seq| app.root(conversation, seq));
            let says = Content {
                sent_at_ms: now_ms,
                body,
                mentions,
            };
            *signed = app
                .signs(
                    conversation,
                    &name,
                    root,
                    Some(says),
                    Version::posted(device),
                )
                .map(|signature| SignedPost {
                    sent_at_ms: now_ms,
                    log: head,
                    signature: signature.value,
                });
        }
        Command::Edit {
            conversation,
            seq,
            body,
            signed: signed @ None,
        } => {
            *signed = app.message(conversation, *seq).and_then(|message| {
                let version = Version {
                    revision: after(&message),
                    edited_at_ms: Some(now_ms),
                    ..Version::posted(device)
                };
                let says = Content {
                    sent_at_ms: message.sent_at_ms?,
                    body,
                    mentions: &message.mentions,
                };
                app.changes(&message, Some(says), version)
                    .map(|signature| SignedEdit {
                        revision: signature.version.revision,
                        edited_at_ms: now_ms,
                        log: head,
                        signature: signature.value,
                    })
            });
        }
        Command::Delete {
            conversation,
            seq,
            signed: signed @ None,
        } => {
            *signed = app.message(conversation, *seq).and_then(|message| {
                let version = Version {
                    revision: after(&message),
                    deleted_at_ms: Some(now_ms),
                    ..Version::posted(device)
                };
                app.changes(&message, None, version)
                    .map(|signature| SignedDelete {
                        revision: signature.version.revision,
                        deleted_at_ms: now_ms,
                        log: head,
                        signature: signature.value,
                    })
            });
        }
        _ => {}
    }
    command
}

/// The number of the next version of a message.
fn after(message: &Message) -> u64 {
    let signed = message.signed.as_ref();
    signed.map_or(0, |signed| signed.signature.version.revision) + 1
}

struct App<'a> {
    head: LogHead,
    host: &'a dyn HostFacts,
    organization: &'a OrgId,
    key: &'a str,
}

impl App<'_> {
    fn message(&self, conversation: &ResourceId, seq: u64) -> Option<Message> {
        self.host.message(conversation, seq)
    }

    /// The name of the message that started the thread `seq` is in.
    fn root(&self, conversation: &ResourceId, seq: u64) -> Option<RootName> {
        let named = self.message(conversation, seq)?;
        let root = match named.thread_root {
            None => named,
            Some(root) => self.message(conversation, root)?,
        };
        Some(RootName::of(&root))
    }

    fn changes(
        &self,
        message: &Message,
        says: Option<Content<'_>>,
        version: Version,
    ) -> Option<MessageSignature> {
        let root = message.thread_root;
        let root = root.and_then(|root| self.root(&message.conversation, root));
        let name = MessageName::of(message)?;
        self.signs(&message.conversation, &name, root, says, version)
    }

    fn signs(
        &self,
        conversation: &ResourceId,
        name: &MessageName,
        root: Option<RootName>,
        says: Option<Content<'_>>,
        version: Version,
    ) -> Option<MessageSignature> {
        let found: Conversation = self.host.conversation(conversation)?;
        let written = Written {
            name,
            place: Place::of(&found)?,
            head: self.head,
            thread_root: root.as_ref(),
            content: says,
        };
        let mut keys = TestKeys::default();
        let key = keys.make(self.key);
        written.sign(self.organization, version, &keys, &key).ok()
    }
}
