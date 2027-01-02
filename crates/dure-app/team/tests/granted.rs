//! What a client is told it may do: the controls it shows.

mod support;

use dure_team::conversation::Visibility;
use dure_team::host::feature::EVERY;
use dure_team::host::{Answer, FoundingName, Query};
use dure_team::id::{KeystoreClass, ResourceId, ResourceKind};
use dure_team::policy::Attested;
use dure_team::resource::{ResourceRef, Scope};
use support::member::Team;
use support::world::{HARBOR, org};

/// What `name` is told they may do in the organization. A question carries
/// no confirmation of its own.
fn granted(team: &Team, name: &str) -> Vec<String> {
    let organization = org(HARBOR);
    let on = ResourceRef::new(
        Scope::Organization(organization.clone()),
        ResourceKind::new("organization").expect("valid"),
        ResourceId::of_organization(&organization),
    );
    let caller = team.caller(name, Attested::No);
    match team
        .host
        .ask(&team.policy, &caller, &Query::Granted { resource: on })
    {
        Ok(Answer::Granted(actions)) => actions.iter().map(ToString::to_string).collect(),
        other => panic!("{name} asks what they may do: {other:?}"),
    }
}

#[test]
fn work_shows_only_the_grants_still_available_to_each_person() {
    let name = FoundingName::Questions {
        name: "Harbor".into(),
    };
    let mut team = Team::named("mina", name);
    assert!(granted(&team, "mina").contains(&"conversation.create".into()));
    team.channel("mina", "questions", Visibility::Private);
    let owner = granted(&team, "mina");
    assert!(owner.contains(&"member.invite".into()));
    assert!(!owner.contains(&"conversation.create".into()));
    let link = team.invite("theo", "organization.member", &["questions"]);
    assert!(granted(&team, "mina").contains(&"member.invite".into()));
    team.ask_to_join(&link);
    team.confirm("mina", "theo");
    for person in ["mina", "theo"] {
        let grants = granted(&team, person);
        for action in [
            "conversation.create",
            "member.invite",
            "dm.open",
            "agent.register",
        ] {
            assert!(!grants.contains(&action.to_owned()), "{person}: {grants:?}");
        }
    }
}

#[test]
fn a_client_is_told_what_its_device_could_confirm() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    let mina = granted(&team, "mina");
    for action in ["organization.read", "conversation.create", "member.invite"] {
        assert!(mina.contains(&action.to_string()), "{action}: {mina:?}");
    }
    // What she is shown is what she would be answered where the host offers
    // it: the audit is hers to read.
    assert!(mina.contains(&"audit.read".to_string()));
    team.host = team.host.clone().with_features(EVERY);
    let audit = Query::Audit {
        after: 0,
        limit: 10,
    };
    let read = team.ask("mina", &audit);
    assert!(matches!(read, Ok(Answer::Audit(_))), "{read:?}");

    let theo = granted(&team, "theo");
    assert!(theo.contains(&"organization.leave".to_string()));
    assert!(theo.contains(&"conversation.create".to_string()));
    assert!(!theo.contains(&"member.invite".to_string()));
}

#[test]
fn a_device_whose_keystore_binds_nothing_is_not_shown_what_it_would_be_refused() {
    let mut team = Team::founded("mina");
    team.add_with_keystore("zoe", "organization.member", KeystoreClass::OS_UNBOUND);
    assert_eq!(
        granted(&team, "zoe"),
        [
            "membership.extend",
            "organization.leave",
            "organization.read"
        ]
    );
}

/// A local caller on no device of its own could confirm nothing, and is
/// shown only what it may do as it is.
#[test]
fn a_caller_on_no_device_is_told_what_it_may_do_now() {
    let team = Team::founded("mina");
    // That it says Mina is there changes nothing.
    let mut caller = team.caller("mina", Attested::Present);
    caller.device = None;
    let organization = org(HARBOR);
    let on = ResourceRef::new(
        Scope::Organization(organization.clone()),
        ResourceKind::new("organization").expect("valid"),
        ResourceId::of_organization(&organization),
    );
    let answered = team
        .host
        .ask(&team.policy, &caller, &Query::Granted { resource: on });
    let Ok(Answer::Granted(actions)) = answered else {
        panic!("{answered:?}");
    };
    let names: Vec<&str> = actions.iter().map(|action| action.as_str()).collect();
    assert_eq!(
        names,
        [
            "conversation.moderate",
            "membership.extend",
            "organization.leave",
            "organization.read"
        ]
    );
}
