//! One management command: checked against this app's own log, named at the
//! system's prompt, then signed and attested (contract D0, sections 4.7
//! and 7).
//!
//! What is to be signed is worked out first. The prompt is written from it,
//! and the approval never leaves [`Workspace::sign`].

use std::fmt;

use dure_team::host::Command;
use dure_team::id::{ClientId, DeviceKind, Handle, PrincipalId, ResourceId, RoleName};
use dure_team::identity::{
    Change, Departed, Entry, InvalidEntry, Invitation, JoinCode, Joiner, KeyUnavailable, LogEntry,
    Member, MemberDevice, Membership, MembershipLog, NoAuthority, NotSigned, PublicKey, Signed,
    Statement, Trust,
};
use dure_team::names::role;

use super::client::ClientError;
use super::command::{Attested, Sender};
use super::keystore::Class;
use super::presence::{self, Action, Presence, PresenceError, Request};

/// One organization as the app's own records have it.
#[derive(Clone, Copy)]
pub struct Workspace<'a> {
    pub name: &'a str,
    pub root_key: &'a PublicKey,
    /// The log as this app checked it, never as a host lists it.
    pub log: &'a MembershipLog,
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
    /// Lets in whoever this app answered.
    Admit {
        /// What they asked with, as this app recorded it when it answered.
        joiner: Joiner,
        /// What this app's record of the invite gives.
        role: RoleName,
        /// The host's choice, and all that is.
        handle: Handle,
        code: JoinCode,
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
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum NotManaged {
    /// The person did not approve it, or could not be asked.
    Presence(PresenceError),
    /// The handle the host gave is, or was, somebody else's.
    HandleTaken,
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
            Self::HandleTaken => formatter.write_str("the handle belongs to someone else"),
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
}

impl Workspace<'_> {
    /// Asks the person to approve `management`, signs it, and attests it as
    /// the command `client_id` names. Nothing is signed unless they approve,
    /// and they are asked only about what this app's log allows.
    ///
    /// Blocks while they are asked, so never call it on the main thread. The
    /// log and the invite can change in that time: the host then refuses the
    /// command, and it is asked about and signed again.
    pub fn sign(
        &self,
        management: Management,
        requires: &[&str],
        client_id: &ClientId,
    ) -> Result<Attested, ClientError> {
        let class = Class::named(&self.sender.keys.class());
        let class = class.ok_or(NotManaged::Presence(PresenceError::Unbound))?;
        self.sign_through(management, requires, client_id, |request| {
            presence::approve(class, request)
        })
    }

    fn sign_through(
        &self,
        management: Management,
        requires: &[&str],
        client_id: &ClientId,
        approve: impl FnOnce(&Request<'_>) -> Result<Presence, PresenceError>,
    ) -> Result<Attested, ClientError> {
        let unsigned = self.unsigned(management)?;
        let approved = match approve(&self.request(&unsigned)) {
            // Whoever can't manage can still go, and nobody is asked there.
            Err(PresenceError::Unbound) if matches!(unsigned, Unsigned::Leave(_)) => None,
            answer => Some(answer.map_err(NotManaged::Presence)?),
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
                joiner,
                role,
                handle,
                code,
            } => {
                // A handle has one case only, and the log has those of people
                // who have gone too.
                let mut people = self.log.people();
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
                if self.log.seen().named(&member.person()) {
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
            Management::Leave { at_ms } => {
                let departed = departed(&self.is_in(&by)?, at_ms);
                Unsigned::Leave(self.allowed(Change::Leave { departed })?)
            }
        })
    }

    /// What the person is asked about `unsigned`, from what will be signed.
    fn request<'r>(&'r self, unsigned: &'r Unsigned) -> Request<'r> {
        Request {
            organization: self.sender.organization,
            workspace: self.name,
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
                },
                Unsigned::Remove(_, member) => Action::Remove {
                    person: &member.display_name,
                    handle: &member.handle,
                },
                Unsigned::Leave(_) => Action::Leave,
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
            Unsigned::Leave(change) => Command::LeaveOrganization {
                statement: self.entry(change)?,
            },
        })
    }

    fn trust(&self) -> Trust<'_> {
        Trust {
            organization: self.sender.organization,
            root_key: self.root_key,
            log: self.log,
            keys: self.sender.keys,
        }
    }

    /// `change`, when it could be the next of this app's log.
    fn allowed(&self, change: Change) -> Result<Change, InvalidEntry> {
        self.trust().may_change(&change)?;
        Ok(change)
    }

    /// Someone who is in, as this app has it: the log says so, and the app
    /// never saw them go.
    fn is_in(&self, principal: &PrincipalId) -> Result<Member, NoAuthority> {
        let person = self.log.person(principal);
        person
            .filter(|_| self.trust().is_in(principal))
            .map(|person| person.member)
            .ok_or(NoAuthority::NotIn)
    }

    /// Whether this device's person is an owner now.
    fn owner(&self) -> Result<(), NoAuthority> {
        let person = self.is_in(self.principal);
        if person.is_ok_and(|member| member.is_owner()) {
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
        let newest = self.log.head();
        let entry = self.state(Entry {
            seq: newest.seq + 1,
            prev: newest.hash,
            change,
        })?;
        self.trust().next_entry(&entry)?;
        Ok(Box::new(entry))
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
    use dure_team::identity::{HostFingerprint, JoinerKeys, Random, Seen, SentCommand};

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

    fn code() -> JoinCode {
        JoinCode::of(
            &HostFingerprint::new([1; 32]),
            &OrgId::new("org-harbor").unwrap(),
            &test_key(2),
            &JoinerKeys {
                invite_key: test_key(3),
                person_key: test_key(4),
                device_key: test_key(5),
                random: Random::new([6; 32]),
            },
            &Random::new([7; 32]),
        )
    }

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

    fn admit(joiner: Joiner, role: &str) -> Management {
        Management::Admit {
            handle: Handle::new(&joiner.display_name).unwrap(),
            joiner,
            role: role_name(role),
            code: code(),
        }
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
            conversations: Vec::new(),
            expires_at_ms: 10,
        }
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

        fn workspace(&self) -> Workspace<'_> {
            Workspace {
                name: "Harbor",
                root_key: &self.root_key,
                log: &self.log,
                principal: &self.principal,
                sender: Sender {
                    organization: &self.organization,
                    device: &self.device,
                    keys: &self.keys,
                },
            }
        }

        fn sign_as(&self, class: Class, management: Management) -> Result<Attested, ClientError> {
            self.workspace()
                .sign_through(management, &REQUIRES, &client(), |request| {
                    let words = request.in_english()?;
                    self.asked.borrow_mut().push(words);
                    presence::approve(class, request)
                })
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
        assert_eq!(statement.statement.role.as_str(), role::ORGANIZATION_VIEWER);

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

        let digits = code().to_string();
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
        let app = App::with_theo();
        app.keys.clone().forget().unwrap();
        for error in [
            PresenceError::Cancelled,
            PresenceError::Failed,
            PresenceError::Unavailable,
            PresenceError::Busy,
            PresenceError::Unnamed,
        ] {
            for management in [invite(), remove("theo")] {
                let workspace = app.workspace();
                let answer =
                    workspace.sign_through(management, &REQUIRES, &client(), |_| Err(error));
                assert_eq!(why(answer), NotManaged::Presence(error));
            }
        }
        // Someone who may leave is asked too, where they can be.
        let (_mina, theo) = App::member(role::ORGANIZATION_MEMBER);
        theo.keys.clone().forget().unwrap();
        for error in [PresenceError::Cancelled, PresenceError::Unavailable] {
            let leave = Management::Leave { at_ms: 20 };
            let workspace = theo.workspace();
            let answer = workspace.sign_through(leave, &REQUIRES, &client(), |_| Err(error));
            assert_eq!(why(answer), NotManaged::Presence(error));
        }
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
        ] {
            let answer = theo.sign_as(Class::OsUnbound, management);
            let unbound = NotManaged::Presence(PresenceError::Unbound);
            assert_eq!(why(answer), unbound);
        }
        let unsealed = App::of("mina").sign_as(Class::OsUnbound, create());
        assert!(unsealed.is_err());
    }

    /// The class is that of the keys themselves. Nothing here reads them.
    #[test]
    fn the_public_way_in_asks_the_keys_for_their_class() {
        let mut app = App::with_theo();
        let build = Build {
            debug: true,
            system: Class::OsUnbound,
            bound_keychain: None,
        };
        let account = app.root.path().join("account");
        let system = Keystore::choose(app.root.path(), None, Some(&account), build).unwrap();
        let (person, device) = (*app.keys.person(), *app.keys.device());
        let class = KeystoreClass::new("os_unbound").unwrap();
        app.keys = OrganizationKeys::open(&system, &class, person, device).unwrap();
        let answer = app.workspace().sign(remove("theo"), &REQUIRES, &client());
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
            let Management::Admit {
                joiner, role, code, ..
            } = admit(joiner("eve", test_key(10)), role::ORGANIZATION_MEMBER)
            else {
                unreachable!()
            };
            let handle = Handle::new(taken).unwrap();
            let admit = Management::Admit {
                joiner,
                role,
                handle,
                code,
            };
            assert_eq!(app.refused(admit), NotManaged::HandleTaken);
        }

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
            let workspace = Workspace {
                log: &older,
                ..app.workspace()
            };
            let unasked = |_: &Request<'_>| panic!("nobody is asked");
            let answer = workspace.sign_through(management, &REQUIRES, &client(), unasked);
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
        let workspace = app.workspace();
        assert!(workspace.approves(Some(Class::File)));
        assert!(!workspace.approves(Some(Class::OsUnbound)));
    }
}
