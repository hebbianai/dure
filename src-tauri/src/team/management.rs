//! One management command: checked against this app's own log, named at the
//! system's prompt, then signed and attested (contract D0, sections 4.7
//! and 7).
//!
//! What is to be signed is worked out first. The prompt is written from it,
//! and the approval never leaves [`Workspace::sign`].

use std::fmt;

use dure_team::conversation::{Conversation, ConversationKind};
use dure_team::host::Command;
use dure_team::id::{ClientId, DeviceKind, Handle, PrincipalId, ResourceId, RoleName};
use dure_team::identity::{
    Change, Departed, DeviceCertificate, Entry, HostFingerprint, InvalidEntry, Invitation,
    JoinCode, Joiner, KeyUnavailable, LogEntry, Member, MemberDevice, Membership, MembershipLog,
    NoAuthority, NotSigned, PersonRef, PublicKey, Random, RootName, Signed, Statement, Trust,
};
use dure_team::names::role;

use super::client::ClientError;
use super::command::{Attested, Sender};
use super::join_record::AnsweredJoin;
use super::keystore::Class;
use super::messages::Shown;
use super::presence::{
    self, Action, Author, NativeConfirm, Presence, PresenceError, Request, Restoring,
};

/// What the app's sealed record of an organization says beside its pins: what
/// it is called, and the membership log with everything the app has seen.
///
/// The prompt and every rule go by this, so only the record makes one. Its
/// fields are closed to the rest of the app for that reason.
#[derive(Clone, Copy)]
pub struct SealedState<'a> {
    pub(super) name: &'a str,
    pub(super) log: &'a MembershipLog,
}

/// One organization as the app's own records have it.
#[derive(Clone, Copy)]
pub(super) struct Workspace<'a> {
    pub state: SealedState<'a>,
    /// The host as this app pinned it.
    pub host: HostFingerprint,
    pub root_key: &'a PublicKey,
    /// Who this device's person is.
    pub principal: &'a PrincipalId,
    pub sender: Sender<'a>,
}

/// What a person can be asked to approve.
#[derive(Clone, Debug)]
pub enum Management {
    /// Seals the organization this device created.
    Create {
        handle: Handle,
        display_name: String,
        device_kind: DeviceKind,
    },
    Invite {
        /// The public half of the invite's own key.
        key: PublicKey,
        role: RoleName,
        conversations: Vec<ResourceId>,
        expires_at_ms: u64,
    },
    CancelInvite {
        key: PublicKey,
    },
    /// Lets in whoever this app answered. The code both people compare is
    /// worked out from this and from what the app pinned, and shown nowhere
    /// but at the prompt.
    Admit {
        join: AnsweredJoin,
        /// What the joiner showed once they held the answer.
        revealed: Random,
        /// The host's choice, and all that is.
        handle: Handle,
    },
    /// Turns away someone who waits.
    Refuse {
        joiner: Joiner,
    },
    Remove {
        principal: PrincipalId,
        at_ms: u64,
    },
    Leave {
        at_ms: u64,
    },
    /// Takes down someone else's message, as an owner moderating it.
    TakeDown {
        message: ModeratedMessage,
    },
    /// Opens again an organization its host froze, as an owner who is there,
    /// answering the freeze numbered `freeze`: the newest, as the host lists
    /// it. One signed for an earlier freeze opens no later one.
    Unfreeze {
        freeze: u64,
    },
}

/// A message to take down, as this app checked it before showing it.
///
/// The prompt names its author, so only [`ModeratedMessage::of`] makes one,
/// from what the check showed: its fields are closed to the rest of the app.
/// Who wrote it is then read from the sealed membership log.
#[derive(Clone, Debug)]
pub struct ModeratedMessage {
    conversation: ResourceId,
    /// What the host calls the channel. It is not signed by anyone.
    channel: String,
    /// Its place in the conversation, as the check saw it.
    seq: u64,
    /// The message, by what its author signed or, for an agent's, by its
    /// author and client id.
    name: RootName,
    /// The person whose key the check found on it. `None` for an agent's.
    signed_by: Option<PersonRef>,
}

impl ModeratedMessage {
    /// A message that the check showed, in the channel the host listed it in.
    /// Nothing for a direct conversation, a message of another conversation,
    /// or one that is already gone. A channel the host listed by no name a
    /// person can read is named by its id in the prompt.
    pub(super) fn of(conversation: &Conversation, shown: &Shown) -> Option<Self> {
        let (message, signed_by) = match shown {
            Shown::Signed { message, author } => (message, Some(author.clone())),
            Shown::Agent { message } => (message, None),
            // Gone already, as the host says.
            Shown::Removed { .. } => return None,
        };
        // A channel without a name a person can read is given by its id in
        // the prompt: no name keeps an owner from taking a message down.
        let channel = match conversation.kind {
            ConversationKind::Channel => conversation.name.clone().unwrap_or_default(),
            ConversationKind::Dm | ConversationKind::Unknown => return None,
        };
        let live = message.deleted_at_ms.is_none();
        (message.conversation == conversation.id && live).then(|| Self {
            conversation: conversation.id.clone(),
            channel,
            seq: message.seq,
            name: RootName::of(message),
            signed_by,
        })
    }
}

/// Who wrote a message, as the sealed log has them.
enum Writer {
    Person(Member),
    /// An agent: nobody signed it, and the log names no person by its id.
    Agent,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotManaged {
    /// The person did not approve it, or could not be asked.
    Presence(PresenceError),
    /// The message's author is not who the sealed log and the check agree on.
    UnknownAuthor,
    /// The handle the host gave is, or was, somebody else's.
    HandleTaken,
    /// What the joiner showed is not what they committed to.
    OtherJoin,
    /// Whoever would become an owner joined from a device that could not
    /// approve anything.
    OwnerUnbound,
    /// The log this app has does not allow it.
    Log(InvalidEntry),
    Signing(NotSigned),
}

impl fmt::Display for NotManaged {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Presence(error) => error.fmt(formatter),
            Self::UnknownAuthor => formatter.write_str("who wrote this message is not known"),
            Self::HandleTaken => formatter.write_str("the handle belongs to someone else"),
            Self::OtherJoin => formatter.write_str("this is not the join that was answered"),
            Self::OwnerUnbound => {
                formatter.write_str("this person's device cannot act as an owner's")
            }
            Self::Log(InvalidEntry::NoAuthority(error)) => formatter.write_str(match error {
                NoAuthority::NotAnOwner => "only an owner can do this",
                NoAuthority::LastOwner => "the last owner cannot leave",
                NoAuthority::Themselves => "an owner leaves and does not remove themselves",
                NoAuthority::AlreadyIn | NoAuthority::SeenGone => {
                    "this person was in the workspace before"
                }
                NoAuthority::NotIn => "this person is not in the workspace",
            }),
            Self::Log(InvalidEntry::Broken(_)) => {
                formatter.write_str("the workspace's members changed")
            }
            Self::Signing(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for NotManaged {}

impl From<PresenceError> for NotManaged {
    fn from(error: PresenceError) -> Self {
        Self::Presence(error)
    }
}

impl From<InvalidEntry> for NotManaged {
    fn from(error: InvalidEntry) -> Self {
        Self::Log(error)
    }
}

impl From<NoAuthority> for NotManaged {
    fn from(error: NoAuthority) -> Self {
        Self::Log(error.into())
    }
}

impl From<NotSigned> for NotManaged {
    fn from(error: NotSigned) -> Self {
        Self::Signing(error)
    }
}

impl From<KeyUnavailable> for NotManaged {
    fn from(error: KeyUnavailable) -> Self {
        Self::Signing(NotSigned::Key(error))
    }
}

/// What will be signed or sent once the person approves.
enum Unsigned {
    Seal(Change, MemberDevice),
    Invite(Invitation),
    CancelInvite(PublicKey),
    Confirm(Member, JoinCode),
    Refuse(Joiner),
    /// With whom the log has under that id.
    Remove(Change, Member),
    Leave(Change),
    TakeDown(ModeratedMessage, Writer),
    Unfreeze(u64),
}

impl Workspace<'_> {
    /// Asks the person to approve `management`, signs it, and attests it as
    /// the command `client_id` names. Nothing is signed unless they approve,
    /// and they are asked only about what this app's log allows.
    ///
    /// Blocks while they are asked, so never call it on the main thread. The
    /// log and the invite can change in that time: the host then refuses the
    /// command, and it is asked about and signed again.
    pub(super) fn sign(
        &self,
        management: Management,
        requires: &[&str],
        client_id: &ClientId,
        native: &dyn Fn(&NativeConfirm) -> bool,
    ) -> Result<Attested, ClientError> {
        let class = Class::named(&self.sender.keys.class());
        let class = class.ok_or(NotManaged::Presence(PresenceError::Unbound))?;
        self.sign_through(
            management,
            requires,
            client_id,
            |request| presence::approve(class, request),
            |request| presence::confirm_natively(request, native),
        )
    }

    fn sign_through(
        &self,
        management: Management,
        requires: &[&str],
        client_id: &ClientId,
        approve: impl FnOnce(&Request<'_>) -> Result<Presence, PresenceError>,
        confirm: impl FnOnce(&Request<'_>) -> Result<(), PresenceError>,
    ) -> Result<Attested, ClientError> {
        let unsigned = self.unsigned(management)?;
        let approved = {
            let request = self.request(&unsigned);
            match approve(&request) {
                // Whoever can't manage can still go. Where the system can't
                // ask, a native dialog with the same words does, which no
                // page can answer: no page can make the person leave.
                Err(PresenceError::Unbound) if matches!(unsigned, Unsigned::Leave(_)) => {
                    confirm(&request).map_err(NotManaged::Presence)?;
                    None
                }
                answer => Some(answer.map_err(NotManaged::Presence)?),
            }
        };
        let command = self.signed(unsigned)?;
        self.sender.attest(requires, &command, client_id, approved)
    }

    /// What `management` comes to in this app's log, when the log allows it.
    fn unsigned(&self, management: Management) -> Result<Unsigned, NotManaged> {
        let by = self.principal.clone();
        if !matches!(
            management,
            Management::Create { .. } | Management::Leave { .. }
        ) {
            self.owner()?;
        }
        Ok(match management {
            Management::Create {
                handle,
                display_name,
                device_kind,
            } => {
                let device = MemberDevice {
                    principal: by.clone(),
                    device: self.sender.device.clone(),
                    device_key: *self.sender.keys.device(),
                    device_kind,
                    keystore_class: self.sender.keys.class(),
                };
                let member = Member {
                    principal: by.clone(),
                    person_key: *self.sender.keys.person(),
                    role: RoleName::new(role::ORGANIZATION_OWNER)
                        .expect("the core's role is a name"),
                    handle,
                    display_name,
                };
                Unsigned::Seal(self.allowed(Change::Member { by, member })?, device)
            }
            Management::Invite {
                key,
                role,
                conversations,
                expires_at_ms,
            } => Unsigned::Invite(Invitation {
                by,
                key,
                role,
                conversations,
                expires_at_ms,
            }),
            Management::CancelInvite { key } => Unsigned::CancelInvite(key),
            Management::Admit {
                join,
                revealed,
                handle,
            } => {
                let code = join
                    .code(
                        revealed,
                        &self.host,
                        self.sender.organization,
                        self.root_key,
                    )
                    .ok_or(NotManaged::OtherJoin)?;
                let (joiner, role) = join.into_joiner();
                // A handle has one case only, and the log has those of people
                // who have gone too.
                let mut people = self.state.log.people();
                if people.any(|person| person.member.handle == handle) {
                    return Err(NotManaged::HandleTaken);
                }
                let class = Class::named(&joiner.keystore_class);
                if role.as_str() == role::ORGANIZATION_OWNER && !self.approves(class) {
                    return Err(NotManaged::OwnerUnbound);
                }
                let member = Member {
                    principal: joiner.principal,
                    person_key: joiner.person_key,
                    role,
                    handle,
                    display_name: joiner.display_name,
                };
                // Not even when the log that named them was set aside since.
                if self.state.log.seen().named(&member.person()) {
                    return Err(NoAuthority::AlreadyIn.into());
                }
                Unsigned::Confirm(member, code)
            }
            Management::Refuse { joiner } => Unsigned::Refuse(joiner),
            Management::Remove { principal, at_ms } => {
                let member = self.is_in(&principal)?;
                let departed = departed(&member, at_ms);
                Unsigned::Remove(self.allowed(Change::Removal { by, departed })?, member)
            }
            Management::TakeDown { message } => {
                let writer = self.writer(&message)?;
                Unsigned::TakeDown(message, writer)
            }
            Management::Unfreeze { freeze } => Unsigned::Unfreeze(freeze),
            Management::Leave { at_ms } => {
                let departed = departed(&self.own()?, at_ms);
                Unsigned::Leave(self.allowed(Change::Leave { departed })?)
            }
        })
    }

    /// What the person is asked about `unsigned`, from what will be signed.
    fn request<'r>(&'r self, unsigned: &'r Unsigned) -> Request<'r> {
        Request {
            organization: self.sender.organization,
            workspace: self.state.name,
            action: match unsigned {
                Unsigned::Seal(..) => Action::Create,
                Unsigned::Invite(invitation) => Action::Invite {
                    role: &invitation.role,
                },
                Unsigned::CancelInvite(_) => Action::CancelInvite,
                Unsigned::Confirm(member, code) => Action::Admit {
                    code,
                    role: &member.role,
                    person: &member.display_name,
                    handle: &member.handle,
                },
                Unsigned::Refuse(joiner) => Action::Refuse {
                    person: &joiner.display_name,
                    principal: &joiner.principal,
                },
                Unsigned::Remove(_, member) => Action::Remove {
                    person: &member.display_name,
                    handle: &member.handle,
                },
                Unsigned::Leave(_) => Action::Leave,
                Unsigned::TakeDown(message, writer) => Action::TakeDown {
                    author: match writer {
                        Writer::Person(member) => Author::Person {
                            name: &member.display_name,
                            handle: &member.handle,
                        },
                        Writer::Agent => Author::Agent,
                    },
                    channel: &message.channel,
                    conversation: &message.conversation,
                },
                Unsigned::Unfreeze(_) => Action::Unfreeze,
            },
        }
    }

    /// The command with every statement in it signed by this person.
    fn signed(&self, unsigned: Unsigned) -> Result<Command, NotManaged> {
        Ok(match unsigned {
            Unsigned::Seal(change, device) => Command::Seal {
                certificate: self.entry(change)?,
                device_certificate: Box::new(self.state(device)?),
            },
            Unsigned::Invite(invitation) => Command::Invite {
                statement: self.state(invitation)?,
            },
            Unsigned::CancelInvite(key) => Command::CancelInvite { key },
            Unsigned::Confirm(member, _) => Command::ConfirmMember {
                certificate: self.entry(Change::Member {
                    by: self.principal.clone(),
                    member,
                })?,
            },
            Unsigned::Refuse(joiner) => Command::RefuseJoin {
                principal: joiner.principal,
            },
            Unsigned::Remove(change, _) => Command::RemoveMember {
                statement: self.entry(change)?,
            },
            Unsigned::TakeDown(
                ModeratedMessage {
                    conversation,
                    seq,
                    name,
                    ..
                },
                _,
            ) => Command::Moderate {
                conversation,
                seq,
                name,
            },
            Unsigned::Leave(change) => Command::LeaveOrganization {
                statement: self.entry(change)?,
            },
            Unsigned::Unfreeze(freeze) => Command::Unfreeze { freeze },
        })
    }

    fn trust(&self) -> Trust<'_> {
        self.trust_in(self.state.log)
    }

    /// The rules of the membership log, at the end of `log`.
    fn trust_in<'l>(&'l self, log: &'l MembershipLog) -> Trust<'l> {
        Trust {
            organization: self.sender.organization,
            root_key: self.root_key,
            log,
            keys: self.sender.keys,
        }
    }

    /// Asks the person once about the first changes of `batch`, as many as
    /// one prompt shows whole and at most [`presence::MOST_RESTORED`], each
    /// named (#1402, PR 4): one approval for each change it names, in order,
    /// taken by signing it again with [`Self::sign_restored`]. Only an owner
    /// is asked.
    ///
    /// Blocks while they are asked, so never call it on the main thread.
    pub(super) fn approve_restore(
        &self,
        batch: &[ToRestore],
    ) -> Result<Vec<Presence>, ClientError> {
        self.owner().map_err(NotManaged::from)?;
        let class = Class::named(&self.sender.keys.class());
        let class = class.ok_or(NotManaged::Presence(PresenceError::Unbound))?;
        let items: Vec<Restoring<'_>> = batch.iter().map(ToRestore::item).collect();
        let request = Request {
            organization: self.sender.organization,
            workspace: self.state.name,
            action: Action::Restore { items: &items },
        };
        Ok(presence::approve_each(class, &request).map_err(NotManaged::from)?)
    }

    /// Signs `restoring` as the next entry of `followed`, this app's reading
    /// of the host's log, and of `host`, that log as the host has it; both
    /// allow it there, and both take it after. Each is extended by it, for
    /// the next. Attested with `approved`, one of the approvals the person
    /// gave for this very change.
    pub(super) fn sign_restored(
        &self,
        restoring: &ToRestore,
        followed: &mut MembershipLog,
        host: &mut MembershipLog,
        approved: Presence,
        client_id: &ClientId,
    ) -> Result<Attested, ClientError> {
        let change = &restoring.change;
        for log in [&*followed, &*host] {
            self.trust_in(log)
                .may_change(change)
                .map_err(NotManaged::from)?;
        }
        let newest = followed.head();
        let entry = self
            .state(Entry {
                seq: newest.seq + 1,
                prev: newest.hash,
                change: change.clone(),
            })
            .map_err(NotManaged::from)?;
        for log in [&mut *followed, &mut *host] {
            self.trust_in(log)
                .next_entry(&entry)
                .map_err(NotManaged::from)?;
            log.extend(
                self.sender.organization,
                self.root_key,
                self.sender.keys,
                [&entry],
            )
            .map_err(|broken| NotManaged::Log(InvalidEntry::Broken(broken)))?;
        }
        let command = Command::ExtendLog {
            entry: Box::new(entry),
            device_certificate: restoring.device.clone().map(Box::new),
        };
        self.sender
            .attest(&["members.v1"], &command, client_id, Some(approved))
    }

    /// `change`, when it could be the next of this app's log.
    fn allowed(&self, change: Change) -> Result<Change, InvalidEntry> {
        self.trust().may_change(&change)?;
        Ok(change)
    }

    /// Someone who is in, as this app has it: the log says so, and the app
    /// never saw them go.
    fn is_in(&self, principal: &PrincipalId) -> Result<Member, NoAuthority> {
        let person = self.state.log.person(principal);
        person
            .filter(|_| self.trust().is_in(principal))
            .map(|person| person.member)
            .ok_or(NoAuthority::NotIn)
    }

    /// This device's person, while they are in. A host can give their id to
    /// someone else on another log, so it is their key that says who it is.
    fn own(&self) -> Result<Member, NoAuthority> {
        let member = self.is_in(self.principal)?;
        if &member.person_key == self.sender.keys.person() {
            Ok(member)
        } else {
            Err(NoAuthority::NotIn)
        }
    }

    /// Who wrote `message`, by the sealed log: a person when the check found
    /// the key the log gives that id, an agent when nobody signed it and the
    /// log names no person by that id. Anything else is refused.
    fn writer(&self, message: &ModeratedMessage) -> Result<Writer, NotManaged> {
        let name = &message.name;
        let logged = self.state.log.person(&name.principal);
        match (&message.signed_by, logged, &name.device) {
            (Some(signer), Some(logged), Some(_))
                if signer.principal == name.principal
                    && signer.person_key == logged.member.person_key =>
            {
                Ok(Writer::Person(logged.member))
            }
            (None, None, None) => Ok(Writer::Agent),
            _ => Err(NotManaged::UnknownAuthor),
        }
    }

    /// Whether this device's person is an owner now.
    fn owner(&self) -> Result<(), NoAuthority> {
        if self.own().is_ok_and(|member| member.is_owner()) {
            Ok(())
        } else {
            Err(NoAuthority::NotAnOwner)
        }
    }

    /// Whether a device that keeps its keys under `class` can have an
    /// approval count. A test root's counts only beside this app's own.
    fn approves(&self, class: Option<Class>) -> bool {
        match class {
            Some(Class::OsBound) => true,
            Some(Class::File) => Class::named(&self.sender.keys.class()) == Some(Class::File),
            Some(Class::OsUnbound) | None => false,
        }
    }

    fn state<T: Statement>(&self, statement: T) -> Result<Signed<T>, NotSigned> {
        let Sender {
            organization, keys, ..
        } = self.sender;
        Signed::sign(statement, organization, keys, keys.person())
    }

    /// `change` as the next entry of the log, as every app will read it.
    fn entry(&self, change: Change) -> Result<Box<LogEntry>, NotManaged> {
        let newest = self.state.log.head();
        let entry = self.state(Entry {
            seq: newest.seq + 1,
            prev: newest.hash,
            change,
        })?;
        self.trust().next_entry(&entry)?;
        Ok(Box::new(entry))
    }
}

/// One of the person's own changes a host that went back lost, as a restore
/// signs it again: with whom it is about, by the names the log has them, and
/// for an admission the certificate of their device this app kept.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct ToRestore {
    pub change: Change,
    /// Whom it removes or admits.
    pub member: Member,
    pub device: Option<DeviceCertificate>,
}

impl ToRestore {
    fn item(&self) -> Restoring<'_> {
        let Member {
            display_name,
            handle,
            role,
            ..
        } = &self.member;
        match self.change {
            Change::Member { .. } => Restoring::Admit {
                person: display_name,
                handle,
                role,
            },
            _ => Restoring::Remove {
                person: display_name,
                handle,
            },
        }
    }
}

fn departed(member: &Member, at_ms: u64) -> Departed {
    Departed {
        principal: member.principal.clone(),
        person_key: member.person_key,
        at_ms,
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;

    use dure_team::id::{DeviceId, KeystoreClass, OrgId};
    use dure_team::identity::{JoinerKeys, Seen, SentCommand};

    use super::super::keys::{test_key, OrganizationKeys};
    use super::super::keystore::{test_file_store, Build, Keystore};
    use super::*;

    const REQUIRES: [&str; 1] = ["members.v1"];

    /// One workspace as one member's app has it, with real keys in a
    /// disposable root.
    struct App {
        root: tempfile::TempDir,
        keys: OrganizationKeys,
        root_key: PublicKey,
        organization: OrgId,
        principal: PrincipalId,
        device: DeviceId,
        log: MembershipLog,
        /// Every entry of the log, as a host keeps them.
        entries: Vec<LogEntry>,
        /// What the person was asked about, in order.
        asked: RefCell<Vec<String>>,
        /// What native dialogs were asked, in English.
        confirmed: RefCell<Vec<String>>,
    }

    /// What kept a command from being made.
    fn why(answer: Result<Attested, ClientError>) -> NotManaged {
        match answer {
            Err(ClientError::Management(error)) => error,
            other => panic!("{other:?}"),
        }
    }

    fn client() -> ClientId {
        ClientId::new("client-1").unwrap()
    }

    fn role_name(name: &str) -> RoleName {
        RoleName::new(name).unwrap()
    }

    const HOST: HostFingerprint = HostFingerprint::new([1; 32]);

    fn joiner(name: &str, person_key: PublicKey) -> Joiner {
        Joiner {
            principal: PrincipalId::new(format!("person-{name}")).unwrap(),
            device: DeviceId::new(format!("mdev-{name}")).unwrap(),
            person_key,
            device_key: test_key(40),
            display_name: name.to_owned(),
            device_kind: DeviceKind::new("desktop").unwrap(),
            keystore_class: KeystoreClass::new("os_bound").unwrap(),
        }
    }

    /// The join of `joiner`, answered, and what they then showed.
    fn answered(joiner: Joiner, role: &str) -> (AnsweredJoin, Random) {
        let opened = JoinerKeys {
            invite_key: test_key(3),
            person_key: joiner.person_key,
            device_key: joiner.device_key,
            random: Random::new([6; 32]),
        };
        let join = AnsweredJoin::answered(
            opened.invite_key,
            role_name(role),
            opened.commitment(),
            joiner,
            Random::new([7; 32]),
        );
        (join, opened.random)
    }

    fn admit_as(joiner: Joiner, role: &str, handle: &str) -> Management {
        let (join, revealed) = answered(joiner, role);
        Management::Admit {
            join,
            revealed,
            handle: Handle::new(handle).unwrap(),
        }
    }

    fn admit(joiner: Joiner, role: &str) -> Management {
        let handle = joiner.display_name.clone();
        admit_as(joiner, role, &handle)
    }

    fn remove(name: &str) -> Management {
        Management::Remove {
            principal: PrincipalId::new(format!("person-{name}")).unwrap(),
            at_ms: 20,
        }
    }

    fn invite() -> Management {
        Management::Invite {
            key: test_key(8),
            role: role_name(role::ORGANIZATION_VIEWER),
            conversations: vec![ResourceId::new("plans").unwrap()],
            expires_at_ms: 10,
        }
    }

    /// The channel "plans", as the host lists it.
    fn plans() -> Conversation {
        serde_json::from_value(serde_json::json!({
            "id": "plans", "kind": "channel", "visibility": "open", "name": "plans", "lastSeq": 9,
        }))
        .unwrap()
    }

    /// A message the host served, by `author` from `device` (none for an
    /// agent's), at `seq` in "plans".
    fn served(author: &str, device: Option<&str>, seq: u64) -> dure_team::conversation::Message {
        serde_json::from_value(serde_json::json!({
            "id": format!("m{seq}"), "conversation": "plans", "seq": seq, "author": author,
            "onBehalfOf": [], "body": "hello", "mentions": [], "clientId": format!("c{seq}"),
            "createdAtMs": 1, "device": device,
        }))
        .unwrap()
    }

    /// A message of Theo's that the check showed, at `seq` in "plans".
    fn by_theo(seq: u64) -> ModeratedMessage {
        let author = PersonRef {
            principal: theo_id(),
            person_key: test_key(9),
        };
        let message = served("person-theo", Some("mdev-theo"), seq);
        ModeratedMessage::of(&plans(), &Shown::Signed { message, author }).unwrap()
    }

    /// An agent's message that the check showed in "plans".
    fn by_an_agent() -> ModeratedMessage {
        let message = served("agent-scout", None, 5);
        ModeratedMessage::of(&plans(), &Shown::Agent { message }).unwrap()
    }

    fn theo_id() -> PrincipalId {
        PrincipalId::new("person-theo").unwrap()
    }

    fn create() -> Management {
        Management::Create {
            handle: Handle::new("mina").unwrap(),
            display_name: "mina".into(),
            device_kind: DeviceKind::new("desktop").unwrap(),
        }
    }

    impl App {
        fn of(name: &str) -> Self {
            let (root, keystore) = test_file_store();
            let keys = OrganizationKeys::generate(&keystore).unwrap();
            let principal = PrincipalId::new(format!("person-{name}")).unwrap();
            Self {
                root,
                root_key: *keys.person(),
                organization: OrgId::new("org-harbor").unwrap(),
                principal,
                device: DeviceId::new(format!("mdev-{name}")).unwrap(),
                log: MembershipLog::read_by(*keys.person(), Seen::default()),
                keys,
                entries: Vec::new(),
                asked: RefCell::default(),
                confirmed: RefCell::default(),
            }
        }

        /// Mina's app once she created the workspace and let Theo in.
        fn with_theo() -> Self {
            Self::with(joiner("theo", test_key(9)), role::ORGANIZATION_MEMBER)
        }

        fn with(joiner: Joiner, role: &str) -> Self {
            let mut app = Self::of("mina");
            app.make(create());
            app.make(admit(joiner, role));
            app.asked.take();
            app
        }

        /// The app of someone `owner` let in, at the same place in the log.
        fn member(role: &str) -> (Self, Self) {
            let mut theo = Self::of("theo");
            let mina = Self::with(joiner("theo", *theo.keys.person()), role);
            theo.root_key = mina.root_key;
            theo.log
                .extend(
                    &theo.organization,
                    &theo.root_key,
                    &theo.keys,
                    &mina.entries,
                )
                .unwrap();
            (mina, theo)
        }

        /// The same keys by name, in the system's store. Nothing reads them.
        fn with_system_keys(mut self) -> Self {
            let build = Build {
                debug: true,
                system: Class::OsUnbound,
                bound_keychain: None,
            };
            let root = self.root.path();
            let account = root.join("account");
            let system = Keystore::choose(root, None, Some(&account), build).unwrap();
            let (person, device) = (*self.keys.person(), *self.keys.device());
            let class = KeystoreClass::new("os_unbound").unwrap();
            self.keys = OrganizationKeys::open(&system, &class, person, device).unwrap();
            self
        }

        fn workspace(&self) -> Workspace<'_> {
            Workspace {
                state: SealedState {
                    name: "Harbor",
                    log: &self.log,
                },
                host: HOST,
                root_key: &self.root_key,
                principal: &self.principal,
                sender: Sender {
                    organization: &self.organization,
                    device: &self.device,
                    keys: &self.keys,
                },
            }
        }

        fn sign_as(&self, class: Class, management: Management) -> Result<Attested, ClientError> {
            self.sign_confirming(class, management, Ok(()))
        }

        /// As `sign_as`, where a native dialog answers `confirmed`.
        fn sign_confirming(
            &self,
            class: Class,
            management: Management,
            confirmed: Result<(), PresenceError>,
        ) -> Result<Attested, ClientError> {
            self.workspace().sign_through(
                management,
                &REQUIRES,
                &client(),
                |request| {
                    let words = request.in_english()?;
                    self.asked.borrow_mut().push(words);
                    presence::approve(class, request)
                },
                |request| {
                    let words = request.in_english()?;
                    self.confirmed.borrow_mut().push(words);
                    confirmed
                },
            )
        }

        fn refused(&self, management: Management) -> NotManaged {
            why(self.sign_as(Class::File, management))
        }

        /// What the host reads from what was sent, when the attestation holds
        /// for exactly those bytes and says the person was there. An entry is
        /// then read into the log, as every member's app does.
        fn make(&mut self, management: Management) -> Command {
            let sent = self.sign_as(Class::File, management).unwrap();
            assert!(sent.attestation.presence);
            let command = self.received(&sent);
            if let Command::Seal {
                certificate: entry, ..
            }
            | Command::ConfirmMember { certificate: entry }
            | Command::RemoveMember { statement: entry }
            | Command::LeaveOrganization { statement: entry } = &command
            {
                self.log
                    .extend(&self.organization, &self.root_key, &self.keys, [&**entry])
                    .unwrap();
                self.entries.push(LogEntry::clone(entry));
            }
            command
        }

        fn received(&self, sent: &Attested) -> Command {
            assert!(self.holds(sent, &sent.frame));
            let frame: serde_json::Value = serde_json::from_slice(&sent.frame).unwrap();
            assert_eq!(frame["frame"], "command");
            assert_eq!(frame["requires"], serde_json::json!(REQUIRES));
            serde_json::from_value(frame["document"].clone()).unwrap()
        }

        fn holds(&self, sent: &Attested, bytes: &[u8]) -> bool {
            let command = SentCommand {
                organization: &self.organization,
                client_id: &client(),
                bytes,
            };
            let device = self.keys.device();
            sent.attestation.holds(&command, device, &self.keys)
        }
    }

    #[test]
    fn what_is_signed_is_what_the_person_was_asked_about() {
        let mut app = App::of("mina");
        let Command::Seal {
            device_certificate, ..
        } = app.make(create())
        else {
            panic!("another command")
        };
        let person = app.keys.person();
        assert!(device_certificate.holds(&app.organization, person, &app.keys));
        assert_eq!(&device_certificate.statement.device_key, app.keys.device());
        let class = device_certificate.statement.keystore_class;
        assert_eq!(class, app.keys.class());

        let Command::Invite { statement } = app.make(invite()) else {
            panic!("another command")
        };
        assert!(app.workspace().trust().invite(&statement));
        assert_eq!(
            statement.statement,
            Invitation {
                by: app.principal.clone(),
                key: test_key(8),
                role: role_name(role::ORGANIZATION_VIEWER),
                conversations: vec![ResourceId::new("plans").unwrap()],
                expires_at_ms: 10,
            }
        );

        let key = test_key(8);
        let cancelled = app.make(Management::CancelInvite { key });
        assert_eq!(cancelled, Command::CancelInvite { key });

        let theo = joiner("theo", test_key(9));
        app.make(admit(theo.clone(), role::ORGANIZATION_MEMBER));
        let logged = app.log.person(&theo.principal).unwrap();
        assert_eq!(logged.member.person_key, theo.person_key);
        assert_eq!(logged.member.role.as_str(), role::ORGANIZATION_MEMBER);

        app.make(remove("theo"));
        assert!(!app.log.person(&theo.principal).unwrap().is_in());

        let eve = joiner("eve", test_key(10));
        let refused = app.make(Management::Refuse {
            joiner: eve.clone(),
        });
        let principal = eve.principal;
        assert_eq!(refused, Command::RefuseJoin { principal });

        // The host takes down the message the person was shown, and no other
        // at that place.
        let message = by_theo(4);
        let name = message.name.clone();
        let taken_down = app.make(Management::TakeDown { message });
        let conversation = ResourceId::new("plans").unwrap();
        assert_eq!(
            taken_down,
            Command::Moderate {
                conversation,
                seq: 4,
                name
            }
        );

        // The code of exactly this join, from what this app pinned.
        let (join, random) = answered(theo, role::ORGANIZATION_MEMBER);
        let code = join
            .code(random, &HOST, &app.organization, &app.root_key)
            .expect("her random opens what she committed to");
        let digits = code.to_string();
        let compared = format!("{}\u{00A0}{}", &digits[..3], &digits[3..]);
        assert_eq!(
            app.asked.take(),
            [
                "create “Harbor”",
                "invite someone to “Harbor” as a viewer",
                "cancel an invite to “Harbor”",
                &format!(
                    "admit the person who read you {compared}, and nobody else, to “Harbor” \
                     as a member. They join as “theo” (@theo)"
                ),
                "remove @theo from “Harbor” (“theo”)",
                "turn away the person asking to join “Harbor” as “eve”",
                "take down a message by “theo” (@theo) in “plans” of “Harbor”",
            ]
        );
    }

    #[test]
    fn an_approval_covers_only_the_bytes_it_was_given_for() {
        let app = App::with_theo();
        let sent = app.sign_as(Class::File, remove("theo")).unwrap();
        let mut other = sent.frame.clone();
        other.push(b' ');
        assert!(app.holds(&sent, &sent.frame));
        assert!(!app.holds(&sent, &other));
    }

    /// Every way of not being approved, for everything that can be asked. The
    /// private keys are gone, so signing first would fail in another way.
    #[test]
    fn no_key_is_used_without_an_approval() {
        let creating = App::of("mina");
        let (mina, theo) = App::member(role::ORGANIZATION_MEMBER);
        for app in [&creating, &mina, &theo] {
            app.keys.clone().forget().unwrap();
        }
        let everything = || {
            let eve = || joiner("eve", test_key(10));
            [
                (&creating, create()),
                (&mina, invite()),
                (&mina, Management::CancelInvite { key: test_key(8) }),
                (&mina, admit(eve(), role::ORGANIZATION_MEMBER)),
                (&mina, Management::Refuse { joiner: eve() }),
                (&mina, remove("theo")),
                (
                    &mina,
                    Management::TakeDown {
                        message: by_an_agent(),
                    },
                ),
                (&theo, Management::Leave { at_ms: 20 }),
            ]
        };
        for error in [
            PresenceError::Cancelled,
            PresenceError::Failed,
            PresenceError::Unavailable,
            PresenceError::Busy,
            PresenceError::Unnamed,
        ] {
            for (app, management) in everything() {
                let workspace = app.workspace();
                let answer = workspace.sign_through(
                    management,
                    &REQUIRES,
                    &client(),
                    |_| Err(error),
                    |_| Ok(()),
                );
                assert_eq!(why(answer), NotManaged::Presence(error));
            }
        }
    }

    /// An owner who is there opens a frozen organization again, answering
    /// the freeze the host lists; nobody else does.
    #[test]
    fn an_owner_unfreezes_by_the_freeze_it_answers_and_a_member_does_not() {
        let (_mina, theo) = App::member(role::ORGANIZATION_OWNER);
        let sent = theo
            .sign_as(Class::File, Management::Unfreeze { freeze: 3 })
            .unwrap();
        assert!(sent.attestation.presence);
        assert_eq!(theo.received(&sent), Command::Unfreeze { freeze: 3 });
        let asked = theo.asked.borrow();
        assert!(asked.last().unwrap().starts_with("open “"), "{asked:?}");
        drop(asked);

        let (_mina, member) = App::member(role::ORGANIZATION_MEMBER);
        let refused = member.sign_as(Class::File, Management::Unfreeze { freeze: 3 });
        assert_eq!(
            why(refused),
            NotManaged::Log(InvalidEntry::NoAuthority(NoAuthority::NotAnOwner))
        );
    }

    /// Someone whose keystore lets them manage nothing can still go. Nobody
    /// says they were there.
    #[test]
    fn an_unbound_device_leaves_and_does_nothing_else() {
        let (_mina, theo) = App::member(role::ORGANIZATION_OWNER);
        let left = theo
            .sign_as(Class::OsUnbound, Management::Leave { at_ms: 20 })
            .unwrap();
        assert!(!left.attestation.presence);
        let Command::LeaveOrganization { statement } = theo.received(&left) else {
            panic!("another command")
        };
        assert!(statement.holds(&theo.organization, theo.keys.person(), &theo.keys));

        for management in [
            invite(),
            Management::CancelInvite { key: test_key(8) },
            admit(joiner("eve", test_key(10)), role::ORGANIZATION_MEMBER),
            Management::Refuse {
                joiner: joiner("eve", test_key(10)),
            },
            remove("mina"),
            Management::TakeDown {
                message: by_an_agent(),
            },
        ] {
            let answer = theo.sign_as(Class::OsUnbound, management);
            let unbound = NotManaged::Presence(PresenceError::Unbound);
            assert_eq!(why(answer), unbound);
        }
        let unsealed = App::of("mina").sign_as(Class::OsUnbound, create());
        assert!(unsealed.is_err());
    }

    /// No system prompt can ask an unbound device, so a native dialog with
    /// the same words does before it leaves: no page can make it leave.
    /// Declined there, nothing is signed.
    #[test]
    fn an_unbound_device_leaves_only_once_confirmed_where_no_page_can_answer() {
        let (_mina, theo) = App::member(role::ORGANIZATION_OWNER);
        let declined = theo.sign_confirming(
            Class::OsUnbound,
            Management::Leave { at_ms: 20 },
            Err(PresenceError::Cancelled),
        );
        assert_eq!(
            why(declined),
            NotManaged::Presence(PresenceError::Cancelled)
        );
        let words = theo.confirmed.borrow().clone();
        assert_eq!(words.len(), 1);
        assert!(words[0].starts_with("leave “"), "{}", words[0]);

        let left = theo
            .sign_as(Class::OsUnbound, Management::Leave { at_ms: 20 })
            .unwrap();
        assert!(!left.attestation.presence);
        assert_eq!(theo.confirmed.borrow().len(), 2);
    }

    /// The class is that of the keys themselves. Nothing here reads them.
    #[test]
    fn the_public_way_in_asks_the_keys_for_their_class() {
        let app = App::with_theo().with_system_keys();
        let answer = app
            .workspace()
            .sign(remove("theo"), &REQUIRES, &client(), &|_| false);
        let unbound = NotManaged::Presence(PresenceError::Unbound);
        assert_eq!(why(answer), unbound);
    }

    /// The log is asked before the person is, and before any key is used.
    #[test]
    fn nobody_is_asked_about_what_the_log_does_not_allow() {
        let mut app = App::with_theo();
        app.make(admit(
            joiner("ada", test_key(11)),
            role::ORGANIZATION_MEMBER,
        ));
        app.make(remove("ada"));
        app.asked.take();
        app.keys.clone().forget().unwrap();

        let log = |error: NoAuthority| NotManaged::Log(error.into());
        assert_eq!(app.refused(remove("eve")), log(NoAuthority::NotIn));
        assert_eq!(app.refused(remove("ada")), log(NoAuthority::NotIn));
        assert_eq!(app.refused(remove("mina")), log(NoAuthority::Themselves));
        let leave = Management::Leave { at_ms: 20 };
        assert_eq!(app.refused(leave), log(NoAuthority::LastOwner));
        assert_eq!(app.refused(create()), log(NoAuthority::AlreadyIn));
        // Theo's key under another name, and Theo's id with another key.
        for twice in [
            joiner("eve", test_key(9)),
            Joiner {
                display_name: "eve".into(),
                ..joiner("theo", test_key(10))
            },
        ] {
            let again = admit(twice, role::ORGANIZATION_MEMBER);
            assert_eq!(app.refused(again), log(NoAuthority::AlreadyIn));
        }
        // A handle of someone who is in, and of someone who has gone.
        for taken in ["theo", "ada"] {
            let eve = joiner("eve", test_key(10));
            let admit = admit_as(eve, role::ORGANIZATION_MEMBER, taken);
            assert_eq!(app.refused(admit), NotManaged::HandleTaken);
        }
        // A joiner who shows something else than they committed to.
        let eve = joiner("eve", test_key(10));
        let (join, _) = answered(eve, role::ORGANIZATION_MEMBER);
        let other = Management::Admit {
            join,
            revealed: Random::new([8; 32]),
            handle: Handle::new("eve").unwrap(),
        };
        assert_eq!(app.refused(other), NotManaged::OtherJoin);

        // Someone who is no owner manages nothing.
        let (_mina, theo) = App::member(role::ORGANIZATION_MEMBER);
        for management in [
            invite(),
            Management::CancelInvite { key: test_key(8) },
            admit(joiner("eve", test_key(10)), role::ORGANIZATION_MEMBER),
            Management::Refuse {
                joiner: joiner("eve", test_key(10)),
            },
            remove("mina"),
            Management::TakeDown {
                message: by_theo(4),
            },
        ] {
            assert_eq!(theo.refused(management), log(NoAuthority::NotAnOwner));
        }
        assert_eq!(app.asked.take(), [""; 0]);
        assert_eq!(theo.asked.take(), [""; 0]);
    }

    /// A host that goes back to an older log does not bring anyone back: not
    /// to be let in again, and not to be asked about.
    #[test]
    fn nobody_this_app_saw_go_comes_back_with_an_older_log() {
        let mut app = App::with_theo();
        app.make(remove("theo"));
        app.asked.take();
        for (kept, management, error) in [
            (
                1,
                admit(joiner("theo", test_key(9)), role::ORGANIZATION_MEMBER),
                NoAuthority::AlreadyIn,
            ),
            (2, remove("theo"), NoAuthority::NotIn),
        ] {
            let seen = app.log.seen().clone();
            let mut older = MembershipLog::read_by(*app.keys.person(), seen);
            older
                .extend(
                    &app.organization,
                    &app.root_key,
                    &app.keys,
                    &app.entries[..kept],
                )
                .unwrap();
            let mut workspace = app.workspace();
            workspace.state.log = &older;
            let unasked = |_: &Request<'_>| panic!("nobody is asked");
            let answer = workspace.sign_through(management, &REQUIRES, &client(), unasked, |_| {
                panic!("nobody is asked")
            });
            assert_eq!(why(answer), NotManaged::Log(error.into()));
        }
    }

    /// An owner who could not pass the presence check could do nothing. A
    /// test root's device is one only beside an app that is one too.
    #[test]
    fn only_a_device_that_can_approve_becomes_an_owners() {
        let app = App::with_theo();
        let from = |class: &str| Joiner {
            keystore_class: KeystoreClass::new(class).unwrap(),
            ..joiner("ada", test_key(11))
        };
        for class in ["os_unbound", "a_class_of_a_later_build"] {
            let owner = admit(from(class), role::ORGANIZATION_OWNER);
            assert_eq!(app.refused(owner), NotManaged::OwnerUnbound);
            let member = admit(from(class), role::ORGANIZATION_MEMBER);
            assert!(app.sign_as(Class::File, member).is_ok());
        }
        for class in ["os_bound", "file"] {
            let owner = admit(from(class), role::ORGANIZATION_OWNER);
            assert!(app.sign_as(Class::File, owner).is_ok());
        }
        assert!(app.workspace().approves(Some(Class::File)));
        let app = app.with_system_keys();
        assert!(app.workspace().approves(Some(Class::OsBound)));
        assert!(!app.workspace().approves(Some(Class::File)));
    }

    /// On another log a host can give someone's id to another person. Whoever
    /// has the id there is not this app's person, whatever they may do.
    #[test]
    fn an_id_alone_does_not_make_anyone_this_apps_person() {
        let (_mina, theo) = App::member(role::ORGANIZATION_OWNER);
        let other = App::of("theo");
        let workspace = Workspace {
            sender: Sender {
                keys: &other.keys,
                ..theo.workspace().sender
            },
            ..theo.workspace()
        };
        for (management, error) in [
            (invite(), NoAuthority::NotAnOwner),
            (
                Management::CancelInvite { key: test_key(8) },
                NoAuthority::NotAnOwner,
            ),
            (remove("mina"), NoAuthority::NotAnOwner),
            (Management::Leave { at_ms: 20 }, NoAuthority::NotIn),
        ] {
            let unasked = |_: &Request<'_>| panic!("nobody is asked");
            let answer = workspace.sign_through(management, &REQUIRES, &client(), unasked, |_| {
                panic!("nobody is asked")
            });
            assert_eq!(why(answer), NotManaged::Log(error.into()));
        }
    }

    /// The name at the prompt is the one the app has for this workspace.
    #[test]
    fn each_workspace_is_asked_about_by_its_own_name() {
        let app = App::with_theo();
        let mut workspace = app.workspace();
        workspace.state.name = "Lighthouse";
        let mut asked = None;
        let answer = workspace.sign_through(
            remove("theo"),
            &REQUIRES,
            &client(),
            |request| {
                asked = request.in_english().ok();
                Err(PresenceError::Cancelled)
            },
            |_| panic!("nobody is asked"),
        );
        assert!(answer.is_err());
        let expected = "remove @theo from “Lighthouse” (“theo”)";
        assert_eq!(asked.as_deref(), Some(expected));
    }

    /// Only a message the check showed, in a channel, can be taken down.
    #[test]
    fn only_a_shown_channel_message_is_one_to_take_down() {
        let agent = || Shown::Agent {
            message: served("agent-scout", None, 5),
        };
        assert!(ModeratedMessage::of(&plans(), &agent()).is_some());
        let mut direct = plans();
        direct.kind = ConversationKind::Dm;
        direct.name = None;
        assert!(ModeratedMessage::of(&direct, &agent()).is_none());
        let mut other = plans();
        other.id = ResourceId::new("other").unwrap();
        assert!(ModeratedMessage::of(&other, &agent()).is_none());
        let mut gone = served("agent-scout", None, 5);
        gone.deleted_at_ms = Some(2);
        let gone = Shown::Agent { message: gone };
        assert!(ModeratedMessage::of(&plans(), &gone).is_none());
    }

    /// The prompt names the author the sealed log has, and an agent only for
    /// what nobody signed and no person wrote.
    #[test]
    fn the_author_is_the_one_the_sealed_log_has() {
        let app = App::with_theo();
        let take_down = |shown: Shown| Management::TakeDown {
            message: ModeratedMessage::of(&plans(), &shown).unwrap(),
        };
        let theo = PersonRef {
            principal: theo_id(),
            person_key: test_key(9),
        };
        let signed = |author: PersonRef, by: &str| Shown::Signed {
            message: served(by, Some("mdev-x"), 4),
            author,
        };
        let agent = |by: &str| Shown::Agent {
            message: served(by, None, 4),
        };
        let theos = take_down(signed(theo.clone(), "person-theo"));
        assert!(app.sign_as(Class::File, theos).is_ok());
        assert!(app
            .sign_as(Class::File, take_down(agent("agent-scout")))
            .is_ok());
        let asked = app.asked.take();
        assert_eq!(
            asked,
            [
                "take down a message by “theo” (@theo) in “plans” of “Harbor”",
                "take down a message by an agent in “plans” of “Harbor”",
            ]
        );
        // Another key under Theo's id; a person's message posing as an
        // agent's; a key the check found for another id; nobody the log has.
        let stranger = PersonRef {
            principal: PrincipalId::new("person-eve").unwrap(),
            person_key: test_key(10),
        };
        let another_key = PersonRef {
            person_key: test_key(10),
            ..theo.clone()
        };
        for shown in [
            signed(another_key, "person-theo"),
            agent("person-theo"),
            signed(theo, "person-mina"),
            signed(stranger, "person-eve"),
        ] {
            assert_eq!(app.refused(take_down(shown)), NotManaged::UnknownAuthor);
        }
        assert_eq!(app.asked.take(), [""; 0]);
    }
}
