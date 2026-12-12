//! Making a team organization: it is founded, and its owner seals it.

mod support;

use std::sync::Arc;

use dure_team::conversation::Visibility;
use dure_team::host::feature::EVERY;
use dure_team::host::{
    Acting, Answer, Command, Disk, Founded, Founding, HostFacts, Newcomer, Query, Refusal, Reply,
    SEAL_WITHIN_MS,
};
use dure_team::id::{ClientId, DeviceKind, KeystoreClass, PrincipalId};
use dure_team::identity::{Change, LogEntry, LogHead, Member, Membership};
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, DenyReason, Policy, PolicyFacts};
use dure_team::principal::{OrganizationKind, Standing};
use support::keys::TestKeys;
use support::member::{
    Team, device_certificate, entry, first_entry, founding, newcomer, on_device, role,
};
use support::world::{HARBOR, NOW, org};

fn empty() -> MemoryHost {
    MemoryHost::empty(org(HARBOR)).with_keys(Arc::new(TestKeys::default()))
}

fn mina() -> Newcomer {
    newcomer("mina", "Mina Park")
}

/// The command that seals what was founded, signed as it should be.
fn seal(founded: &Founded, owner: &Newcomer) -> Command {
    Command::Seal {
        certificate: Box::new(first_entry(founded, owner, "mina person")),
        device_certificate: Box::new(device_certificate(
            &founded.principal,
            &founded.device,
            owner,
            "mina person",
        )),
    }
}

/// Harbor as it is between the two steps.
fn unsealed(owner: &Newcomer) -> (Policy, MemoryHost, Founded) {
    let policy = Policy::v1();
    let mut host = empty();
    let founded = host
        .found(&policy, NOW, &founding("Harbor", owner.clone()))
        .expect("founded");
    (policy, host, founded)
}

/// Nothing is founded where nothing can be kept.
#[test]
fn an_organization_is_not_founded_on_a_full_disk() {
    let mut host = empty();
    let harbor = founding("Harbor", newcomer("mina", "Mina"));
    host.set_disk(Disk::Full);
    let refused = host.found(&Policy::v1(), NOW, &harbor);
    assert_eq!(refused, Err(Refusal::DiskLow));
    assert_eq!(host.written(), 0);
    host.set_disk(Disk::Enough);
    assert!(host.found(&Policy::v1(), NOW, &harbor).is_ok());
}

fn everyone() -> Query {
    Query::Members {
        after: 0,
        superseded_after: 0,
        limit: 50,
    }
}

#[test]
fn a_sealed_organization_has_its_owner_and_nobody_else() {
    let (policy, mut host, founded) = unsealed(&mina());
    assert_eq!(founded.handle.as_str(), "mina-park");
    let caller = on_device(&founded.principal, &founded.device, Attested::Present);
    assert_eq!(
        host.run(&policy, &caller, &seal(&founded, &mina())),
        Ok(Reply::Done)
    );

    let charter = host.charter().expect("it was founded");
    assert_eq!(charter.name, "Harbor");
    assert_eq!(charter.kind, OrganizationKind::Team);
    assert_eq!(charter.root, founded.principal);

    let Ok(Answer::Members(page)) = host.ask(&policy, &caller, &everyone()) else {
        panic!("the owner reads the log");
    };
    assert!(!page.more);
    assert_eq!(page.entries.len(), 1);
    let first = &page.entries[0];
    assert_eq!(first.entry, first_entry(&founded, &mina(), "mina person"));
    let device = first.device.as_ref().expect("her device");
    assert_eq!(device.statement.device, founded.device);
    assert_eq!(host.head().seq, 1);

    // She uses it on the device she founded it on.
    let create = Command::CreateChannel {
        name: "general".to_string(),
        visibility: Visibility::Open,
        client_id: ClientId::new("c-1").expect("valid"),
    };
    let signed = on_device(&founded.principal, &founded.device, Attested::Signed);
    let made = host.run(&policy, &signed, &create);
    assert!(matches!(made, Ok(Reply::Conversation { .. })), "{made:?}");
}

/// An owner is a member too: an open channel someone else made is open to
/// them as to anyone.
#[test]
fn the_owner_reads_open_channels_they_did_not_make() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    team.channel("theo", "general", Visibility::Open);
    assert_eq!(
        team.conversations("mina"),
        [support::world::conversation("general")]
    );
}

/// A hub serves nothing of it at all. Here its founder has a place, and it
/// reaches nothing.
#[test]
fn before_the_seal_whoever_founded_it_reaches_nothing() {
    let (policy, mut host, founded) = unsealed(&mina());
    let caller = on_device(&founded.principal, &founded.device, Attested::Present);
    let not_yet = Refusal::Denied(DenyReason::Standing);
    assert_eq!(
        host.ask(&policy, &caller, &everyone()),
        Err(not_yet.clone())
    );
    let create = Command::CreateChannel {
        name: "general".to_string(),
        visibility: Visibility::Open,
        client_id: ClientId::new("c-1").expect("valid"),
    };
    assert_eq!(host.run(&policy, &caller, &create), Err(not_yet));
    assert!(host.rows().is_empty());
}

#[test]
fn sealing_needs_the_owner_there_on_a_keystore_that_binds_their_key() {
    let (policy, mut host, founded) = unsealed(&mina());
    for (attested, reason) in [
        (Attested::No, DenyReason::NeedsAttestation),
        (Attested::Signed, DenyReason::NeedsPresence),
    ] {
        let caller = on_device(&founded.principal, &founded.device, attested);
        let refused = host.run(&policy, &caller, &seal(&founded, &mina()));
        assert_eq!(refused, Err(Refusal::Denied(reason)));
    }
    // On no device, and as someone else.
    let mut caller = on_device(&founded.principal, &founded.device, Attested::Present);
    caller.device = None;
    assert_eq!(
        host.run(&policy, &caller, &seal(&founded, &mina())),
        Err(Refusal::Denied(DenyReason::Device))
    );
    let theo = on_device(
        &support::world::principal("prn-theo"),
        &founded.device,
        Attested::Present,
    );
    assert_eq!(
        host.run(&policy, &theo, &seal(&founded, &mina())),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );

    // An agent of the founder's is not the founder, also where agents are.
    let mut host = host.clone().with_features(EVERY);
    let mut agent = on_device(&founded.principal, &founded.device, Attested::Present);
    agent.acting = Some(Acting {
        agent: support::world::principal("prn-lead"),
        for_delivery: None,
    });
    assert_eq!(
        host.run(&policy, &agent, &seal(&founded, &mina())),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );

    // Whoever could copy the key could also claim the person is there.
    let mut unbound = mina();
    unbound.keystore_class = KeystoreClass::new(KeystoreClass::OS_UNBOUND).expect("valid");
    let (policy, mut host, founded) = unsealed(&unbound);
    let caller = on_device(&founded.principal, &founded.device, Attested::Present);
    assert_eq!(
        host.run(&policy, &caller, &seal(&founded, &unbound)),
        Err(Refusal::Denied(DenyReason::NeedsAttestation))
    );
}

#[test]
fn an_organization_is_sealed_with_what_its_owner_signed_about_themselves() {
    let (_, _, founded) = unsealed(&mina());
    let says = |key: &str, head: LogHead, change: &dyn Fn(&mut PrincipalId, &mut Member)| {
        let right = first_entry(&founded, &mina(), "mina person")
            .statement
            .change;
        let Change::Member { mut by, mut member } = right else {
            unreachable!("a certificate");
        };
        change(&mut by, &mut member);
        entry(key, head, Change::Member { by, member })
    };
    let start = LogHead::START;
    let mut later = LogHead::START;
    later.seq = 1;
    let theo = || support::world::principal("prn-theo");
    let wrong = [
        says("theo person", start, &|_, _| {}),
        says("mina person", start, &|_, it| {
            it.role = role("organization.member")
        }),
        says("mina person", start, &|_, it| {
            it.display_name = "Theo".to_string()
        }),
        says("mina person", start, &|_, it| {
            it.person_key = TestKeys::public("theo person")
        }),
        says("mina person", start, &|by, _| *by = theo()),
        says("mina person", start, &|_, it| it.principal = theo()),
    ];
    let sealing = |founded: &Founded, certificate: LogEntry| Command::Seal {
        certificate: Box::new(certificate),
        device_certificate: Box::new(device_certificate(
            &founded.principal,
            &founded.device,
            &mina(),
            "mina person",
        )),
    };
    for certificate in wrong {
        let (policy, mut host, founded) = unsealed(&mina());
        let caller = on_device(&founded.principal, &founded.device, Attested::Present);
        let seal = sealing(&founded, certificate);
        assert_eq!(
            host.run(&policy, &caller, &seal),
            Err(Refusal::InvalidSignature("member_certificate".into())),
            "{seal:?}"
        );
        assert!(host.rows().is_empty());
    }
    // It is the first entry, and no other.
    let (policy, mut host, founded) = unsealed(&mina());
    let caller = on_device(&founded.principal, &founded.device, Attested::Present);
    let seal = sealing(&founded, says("mina person", later, &|_, _| {}));
    assert_eq!(
        host.run(&policy, &caller, &seal),
        Err(Refusal::LogOutOfOrder { seq: 0 })
    );

    // The device's certificate is hers too, about the device she came on.
    let mut other = mina();
    other.device_key = TestKeys::public("another device");
    for (newcomer, key) in [(mina(), "theo person"), (other, "mina person")] {
        let (policy, mut host, founded) = unsealed(&mina());
        let certificate = device_certificate(&founded.principal, &founded.device, &newcomer, key);
        let seal = Command::Seal {
            certificate: Box::new(first_entry(&founded, &mina(), "mina person")),
            device_certificate: Box::new(certificate),
        };
        let caller = on_device(&founded.principal, &founded.device, Attested::Present);
        assert_eq!(
            host.run(&policy, &caller, &seal),
            Err(Refusal::InvalidSignature("device_certificate".into()))
        );
    }
}

#[test]
fn sealing_again_changes_nothing() {
    let (policy, mut host, founded) = unsealed(&mina());
    let caller = on_device(&founded.principal, &founded.device, Attested::Present);
    let seal = seal(&founded, &mina());
    assert_eq!(host.run(&policy, &caller, &seal), Ok(Reply::Done));
    let written = host.written();
    assert_eq!(host.run(&policy, &caller, &seal), Ok(Reply::Done));
    // Nor do other words take the place of the ones it was sealed with.
    let mut renamed = mina();
    renamed.display_name = "Mina".to_string();
    let other = Command::Seal {
        certificate: Box::new(first_entry(&founded, &renamed, "mina person")),
        device_certificate: Box::new(device_certificate(
            &founded.principal,
            &founded.device,
            &mina(),
            "mina person",
        )),
    };
    assert_eq!(
        host.run(&policy, &caller, &other),
        Err(Refusal::AlreadyFounded)
    );
    assert_eq!(host.written(), written);
}

#[test]
fn an_organization_that_waits_too_long_is_not_sealed() {
    let (policy, mut host, founded) = unsealed(&mina());
    let mut caller = on_device(&founded.principal, &founded.device, Attested::Present);
    caller.context.now_ms = NOW + SEAL_WITHIN_MS;
    assert_eq!(
        host.run(&policy, &caller, &seal(&founded, &mina())),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
    caller.context.now_ms -= 1;
    assert_eq!(
        host.run(&policy, &caller, &seal(&founded, &mina())),
        Ok(Reply::Done)
    );
    // Sealed, it stays.
    caller.context.now_ms = NOW + 100 * SEAL_WITHIN_MS;
    assert!(host.ask(&policy, &caller, &everyone()).is_ok());
}

#[test]
fn an_organization_is_founded_once() {
    let policy = Policy::v1();
    let mut team = Team::founded("mina");
    let written = team.host.written();
    // Neither again by its owner nor by someone else with their own keys.
    for again in ["mina", "theo"] {
        let refused = team
            .host
            .found(&policy, NOW, &founding("Harbor", newcomer(again, again)));
        assert_eq!(refused.err(), Some(Refusal::AlreadyFounded));
    }
    assert_eq!(team.host.written(), written);
    assert_eq!(team.standing("mina"), Some(Standing::Active));

    // Nor over a personal organization.
    let mut personal = support::world::organization(
        "org-mina",
        OrganizationKind::Personal,
        &[("prn-mina", &["organization.owner"])],
    );
    let refused = personal.found(&policy, NOW, &founding("Harbor", newcomer("theo", "Theo")));
    assert_eq!(refused.err(), Some(Refusal::AlreadyFounded));
    let kind = PolicyFacts::organization(&personal, &org("org-mina")).map(|org| org.kind);
    assert_eq!(kind, Some(OrganizationKind::Personal));
}

#[test]
fn what_a_founder_says_of_themselves_is_checked() {
    let with = |change: &dyn Fn(&mut Newcomer)| {
        let mut newcomer = mina();
        change(&mut newcomer);
        founding("Harbor", newcomer)
    };
    let long = "n".repeat(81);
    let cases: [(Founding, Refusal, &str); 7] = [
        (
            founding("", mina()),
            Refusal::InvalidName("empty".into()),
            "an organization without a name",
        ),
        (
            founding("Har\u{202e}bor", mina()),
            Refusal::InvalidName("invisible_character".into()),
            "an organization whose name reads backwards",
        ),
        (
            with(&|newcomer| newcomer.display_name = long.clone()),
            Refusal::InvalidName("too_long".into()),
            "a name longer than a line",
        ),
        (
            with(&|newcomer| newcomer.display_name = "Mi\u{200b}na".to_string()),
            Refusal::InvalidName("invisible_character".into()),
            "a name that looks like another",
        ),
        (
            with(&|newcomer| newcomer.display_name = "Mina\nOwner".to_string()),
            Refusal::InvalidName("not_one_line".into()),
            "a name of two lines",
        ),
        (
            with(&|newcomer| newcomer.device_kind = DeviceKind::new("backend").expect("valid")),
            Refusal::Unsupported,
            "a backend, which never holds a person's key",
        ),
        (
            with(&|newcomer| newcomer.device_key = newcomer.person_key),
            Refusal::KeyInUse,
            "a device that signs with the person's key",
        ),
    ];
    for (founding, refusal, what) in cases {
        let mut host = empty();
        let founded = host.found(&Policy::v1(), NOW, &founding);
        assert_eq!(founded.err(), Some(refusal), "{what}");
        assert_eq!(host.written(), 0, "{what}");
    }
}

/// An organization that was never founded answers nobody.
#[test]
fn nobody_is_in_an_organization_before_it_is_founded() {
    let caller = support::world::caller("prn-mina");
    assert_eq!(
        empty().ask(&Policy::v1(), &caller, &everyone()),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
}
