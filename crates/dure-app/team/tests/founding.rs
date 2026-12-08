//! Making a team organization: what it starts with, and who may make one.

mod support;

use dure_team::conversation::Visibility;
use dure_team::host::{Answer, Command, HostFacts, Newcomer, Query, Refusal, Reply};
use dure_team::id::{ClientId, PrincipalId};
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, Context, DenyReason, Policy, PolicyFacts};
use dure_team::principal::{DeviceKind, Keystore, OrganizationKind, Standing};
use support::member::{founding, newcomer, on_device};
use support::world::{HARBOR, NOW, org};

fn present() -> Context {
    Context {
        now_ms: NOW,
        attested: Attested::Present,
    }
}

#[test]
fn a_new_organization_has_its_owner_and_nobody_else() {
    let policy = Policy::v1();
    let mut host = MemoryHost::empty(org(HARBOR));
    let founding = founding("Harbor", newcomer("mina", "Mina Park"));
    let founded = host
        .found(&policy, &present(), &founding)
        .expect("the organization is founded");

    let organization = PolicyFacts::organization(&host, &org(HARBOR)).expect("it exists");
    assert_eq!(organization.kind, OrganizationKind::Team);
    assert_eq!(organization.person, None);

    let caller = on_device(&founded.owner, &founded.device, Attested::Present);
    let everyone = Query::People {
        after: None,
        limit: 50,
    };
    let Ok(Answer::People(page)) = host.ask(&policy, &caller, &everyone) else {
        panic!("the owner reads the directory");
    };
    assert_eq!(page.people.len(), 1);
    assert_eq!(page.next, None);
    let owner = &page.people[0];
    assert_eq!(owner.person.id, founded.owner);
    assert_eq!(owner.person.handle.as_str(), "mina");
    assert_eq!(owner.person.display_name, "Mina Park");
    assert_eq!(owner.person.key, founding.owner.key);
    assert_eq!(owner.standing, Standing::Active);
    let roles: Vec<&str> = owner.roles.iter().map(|role| role.as_str()).collect();
    assert_eq!(roles, ["organization.member", "organization.owner"]);

    // The one device is the one it was founded on, as it said it is.
    let devices = host.devices_of(&founded.owner, 10);
    assert_eq!(devices.len(), 1);
    assert_eq!(devices[0].id, founded.device);
    assert_eq!(devices[0].key, founding.owner.device.key);
    assert_eq!(devices[0].kind, DeviceKind::Desktop);
    assert_eq!(devices[0].keystore, Keystore::Bound);
    assert_eq!(devices[0].standing, Standing::Active);
    assert_eq!(devices[0].added_at_ms, NOW);
    assert!(host.rows().len() == 2 && host.log().is_empty());
}

#[test]
fn its_owner_uses_it_on_the_device_it_was_founded_on() {
    let policy = Policy::v1();
    let mut host = MemoryHost::empty(org(HARBOR));
    let founded = host
        .found(
            &policy,
            &present(),
            &founding("Harbor", newcomer("mina", "Mina")),
        )
        .expect("founded");
    let create = Command::CreateChannel {
        name: "general".to_string(),
        visibility: Visibility::Open,
        client_id: ClientId::new("c-1").expect("valid"),
    };
    let signed = on_device(&founded.owner, &founded.device, Attested::Signed);
    let made = host.run(&policy, &signed, &create);
    assert!(matches!(made, Ok(Reply::Conversation { .. })), "{made:?}");
}

#[test]
fn founding_needs_the_person_there() {
    let policy = Policy::v1();
    for (attested, reason) in [
        (Attested::No, DenyReason::NeedsAttestation),
        (Attested::Signed, DenyReason::NeedsPresence),
    ] {
        let mut host = MemoryHost::empty(org(HARBOR));
        let context = Context {
            now_ms: NOW,
            attested,
        };
        let founded = host.found(
            &policy,
            &context,
            &founding("Harbor", newcomer("mina", "Mina")),
        );
        assert_eq!(founded.err(), Some(Refusal::Denied(reason)));
        assert!(PolicyFacts::organization(&host, &org(HARBOR)).is_none());
        assert_eq!(host.written(), 0);
    }
}

#[test]
fn an_organization_is_founded_once() {
    let policy = Policy::v1();
    let mut host = MemoryHost::empty(org(HARBOR));
    let mina = founding("Harbor", newcomer("mina", "Mina"));
    let founded = host.found(&policy, &present(), &mina).expect("founded");
    let written = host.written();

    // Neither again by its owner nor by someone else with their own keys.
    for again in [mina, founding("Harbor", newcomer("theo", "Theo"))] {
        assert_eq!(
            host.found(&policy, &present(), &again).err(),
            Some(Refusal::AlreadyFounded)
        );
    }
    assert_eq!(host.written(), written);
    assert!(host.person(&founded.owner).is_some());

    // Nor over a personal organization.
    let mut personal = support::world::organization(
        "org-mina",
        OrganizationKind::Personal,
        &[("prn-mina", &["organization.owner"])],
    );
    let refused = personal.found(
        &policy,
        &present(),
        &founding("Harbor", newcomer("theo", "Theo")),
    );
    assert_eq!(refused.err(), Some(Refusal::AlreadyFounded));
    let kind = PolicyFacts::organization(&personal, &org("org-mina")).map(|org| org.kind);
    assert_eq!(kind, Some(OrganizationKind::Personal));
}

#[test]
fn what_a_founder_says_of_themselves_is_checked() {
    let policy = Policy::v1();
    let mina = || newcomer("mina", "Mina");
    let with = |change: &dyn Fn(&mut Newcomer)| {
        let mut newcomer = mina();
        change(&mut newcomer);
        founding("Harbor", newcomer)
    };
    let long = "n".repeat(81);
    let cases = [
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
            with(&|newcomer| newcomer.device.kind = DeviceKind::Backend),
            Refusal::InvalidDevice("holds_no_person_key".into()),
            "a backend, which never holds a person's key",
        ),
        (
            with(&|newcomer| newcomer.device.kind = DeviceKind::Unknown),
            Refusal::InvalidDevice("unknown_kind".into()),
            "a kind of device this build does not know",
        ),
        (
            with(&|newcomer| newcomer.device.key = newcomer.key),
            Refusal::InvalidDevice("same_key".into()),
            "a device that signs with the person's key",
        ),
    ];
    for (founding, refusal, what) in cases {
        let mut host = MemoryHost::empty(org(HARBOR));
        let founded = host.found(&policy, &present(), &founding);
        assert_eq!(founded.err(), Some(refusal), "{what}");
        assert_eq!(host.written(), 0, "{what}");
    }
}

/// An organization that was never founded answers nobody.
#[test]
fn nobody_is_in_an_organization_before_it_is_founded() {
    let policy = Policy::v1();
    let host = MemoryHost::empty(org(HARBOR));
    let caller = support::world::caller("prn-mina");
    let everyone = Query::People {
        after: None::<PrincipalId>,
        limit: 50,
    };
    assert_eq!(
        host.ask(&policy, &caller, &everyone),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
}
