//! Putting another person in a channel: the way into a private one.

mod support;

use dure_team::conversation::{Range, Visibility};
use dure_team::host::{Answer, Command, Event, Query, Refusal, Reply};
use dure_team::id::PrincipalKind;
use dure_team::memory::LinkRefusal;
use dure_team::policy::DenyReason;
use dure_team::principal::{PrincipalFacts, Standing};
use dure_team::resource::Scope;
use support::world::{HARBOR, NOW, World, caller, conversation, org, principal};

fn add(id: &str, person: &str) -> Command {
    Command::AddMember {
        conversation: conversation(id),
        person: principal(person),
    }
}

fn reads(world: &World, person: &str, id: &str) -> Result<usize, Refusal> {
    let timeline = Query::Timeline {
        conversation: conversation(id),
        range: Range::Latest,
        limit: 10,
    };
    match world.ask(person, timeline)? {
        Answer::Messages(page) => Ok(page.messages.len()),
        other => panic!("a page of messages: {other:?}"),
    }
}

/// A private channel that is Theo's alone, with one message in it, and an
/// open one everyone reads.
fn private() -> World {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-theo", "plans", Visibility::Private);
    world.post("prn-theo", "plans", None, "a plan", &[]);
    world
}

#[test]
fn a_member_of_a_private_channel_puts_another_person_in_it() {
    let mut world = private();
    let denied = Err(Refusal::Denied(DenyReason::NoGrant));
    assert_eq!(reads(&world, "prn-zoe", "plans"), denied);

    assert_eq!(
        world.run("prn-theo", add("plans", "prn-zoe")),
        Ok(Reply::Done)
    );
    // Zoe is a member like any other: she reads what was said, writes, and
    // puts others in.
    assert_eq!(reads(&world, "prn-zoe", "plans"), Ok(1));
    world.post("prn-zoe", "plans", None, "count me in", &[]);
    // Adding her again changes nothing and writes nothing.
    let written = world.host.written();
    assert_eq!(
        world.run("prn-theo", add("plans", "prn-zoe")),
        Ok(Reply::Done)
    );
    assert_eq!(world.host.written(), written);

    // She is told she is in, and so is whoever was there.
    for watcher in ["prn-zoe", "prn-theo"] {
        let watched = match world.ask(
            watcher,
            Query::Watch {
                after: 0,
                limit: 200,
            },
        ) {
            Ok(Answer::Watched(watched)) => watched,
            other => panic!("watched: {other:?}"),
        };
        let entered = watched.events.iter().any(|sent| {
            sent.event
                == Event::Entered {
                    conversation: conversation("plans"),
                    principal: principal("prn-zoe"),
                }
        });
        assert!(entered, "{watcher}");
    }

    // Mina owns the organization, and that alone opens no private channel
    // to her. Put in it by a member, she moderates there as she does
    // wherever she is a member.
    assert_eq!(reads(&world, "prn-mina", "plans"), denied);
    assert_eq!(
        world.run("prn-zoe", add("plans", "prn-mina")),
        Ok(Reply::Done)
    );
    let moderate = Command::Moderate {
        conversation: conversation("plans"),
        seq: 1,
    };
    assert_eq!(world.run("prn-mina", moderate), Ok(Reply::Done));
}

#[test]
fn only_a_member_of_the_channel_adds_to_it() {
    let mut world = private();
    let no_grant = Refusal::Denied(DenyReason::NoGrant);
    // Not someone outside it, and not the organization's owner from
    // outside it.
    for outsider in ["prn-zoe", "prn-mina", "prn-vera"] {
        assert_eq!(
            world.run(outsider, add("plans", "prn-zoe")),
            Err(no_grant.clone()),
            "{outsider}"
        );
    }
    // Not from a device that does not hold the organization's key.
    let mut unattested = caller("prn-theo");
    unattested.context.attested = false;
    assert_eq!(
        world
            .host
            .run(&world.policy, &unattested, &add("plans", "prn-zoe")),
        Err(Refusal::Denied(DenyReason::NeedsAttestation))
    );
    // Not an agent seated there.
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-theo", "plans", &bot).expect("seated");
    assert_eq!(
        world.as_agent("prn-theo", "bot", NOW, add("plans", "prn-zoe")),
        Err(LinkRefusal::Host(no_grant.clone()))
    );
    assert_eq!(reads(&world, "prn-zoe", "plans"), Err(no_grant.clone()));

    // Someone who reads an open channel without having joined it is no
    // member of it either. Once joined, they add to it as to any channel.
    assert_eq!(
        world.run("prn-zoe", add("general", "prn-theo")),
        Err(no_grant)
    );
    world.join("prn-zoe", "general");
    assert_eq!(
        world.run("prn-zoe", add("general", "prn-theo")),
        Ok(Reply::Done)
    );
    world.post("prn-theo", "general", None, "thanks", &[]);
}

#[test]
fn only_a_person_who_is_in_the_organization_is_added() {
    let mut world = private();
    let bot = world.register("prn-theo", "bot", None);
    let scope = Scope::Organization(org(HARBOR));
    for (id, standing) in [
        ("prn-omar", Standing::Pending),
        ("prn-rosa", Standing::Removed),
    ] {
        world.host.policy_facts().add_principal(
            principal(id),
            PrincipalFacts {
                scope: scope.clone(),
                kind: PrincipalKind::new("person").expect("valid"),
                standing,
                owner: None,
                expires_at_ms: None,
            },
        );
    }
    let written = world.host.written();
    assert_eq!(
        world.run("prn-theo", add("plans", "prn-nobody")),
        Err(Refusal::UnknownPrincipal)
    );
    let agent = Command::AddMember {
        conversation: conversation("plans"),
        person: bot,
    };
    assert_eq!(world.run("prn-theo", agent), Err(Refusal::NotAPerson));
    // Someone not yet confirmed, and someone removed.
    for person in ["prn-omar", "prn-rosa"] {
        assert_eq!(
            world.run("prn-theo", add("plans", person)),
            Err(Refusal::NotInOrganization),
            "{person}"
        );
    }
    // A conversation that does not exist is refused as one he may add
    // nobody to: nothing says which it is.
    assert_eq!(
        world.run("prn-theo", add("nowhere", "prn-zoe")),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    // A direct conversation has its two parties and nobody else.
    let open = Command::OpenDm {
        id: conversation("dm-theo-mina"),
        with: principal("prn-mina"),
        via: conversation("general"),
    };
    assert_eq!(world.host.written(), written);
    world.run("prn-theo", open).expect("opened");
    let written = world.host.written();
    assert_eq!(
        world.run("prn-theo", add("dm-theo-mina", "prn-zoe")),
        Err(Refusal::NotAChannel)
    );
    assert_eq!(world.host.written(), written);
}

#[test]
fn someone_who_only_views_the_organization_is_added_reading_only() {
    let mut world = private();
    assert_eq!(
        world.run("prn-theo", add("plans", "prn-vera")),
        Ok(Reply::Done)
    );
    assert_eq!(reads(&world, "prn-vera", "plans"), Ok(1));
    // She reads there, and does nothing a member does: she neither writes
    // nor adds anyone.
    let denied = Err(Refusal::Denied(DenyReason::NoGrant));
    let hello = world.message("plans", None, "hello", &[]);
    assert_eq!(world.run("prn-vera", hello), denied);
    assert_eq!(world.run("prn-vera", add("plans", "prn-zoe")), denied);
    // Adding her again writes nothing.
    let written = world.host.written();
    assert_eq!(
        world.run("prn-theo", add("plans", "prn-vera")),
        Ok(Reply::Done)
    );
    assert_eq!(world.host.written(), written);

    // Put there by someone else, she is not kept there: she leaves, and
    // reads no more.
    let leave = Command::Leave {
        conversation: conversation("plans"),
    };
    assert_eq!(world.run("prn-vera", leave.clone()), Ok(Reply::Done));
    assert_eq!(reads(&world, "prn-vera", "plans"), Err(denied_reading()));
    assert_eq!(world.run("prn-vera", leave), denied);
}

fn denied_reading() -> Refusal {
    Refusal::Denied(DenyReason::NoGrant)
}

#[test]
fn what_someone_is_added_as_is_what_the_organization_gives_them_now() {
    use dure_team::id::{RelationId, ResourceKind, RoleName};
    use dure_team::policy::{Condition, RelationRow, Subject};
    use dure_team::resource::ResourceRef;

    let mut world = private();
    // Vera views Harbor. She was a member for a while: that row has run
    // out, and is still stored.
    let lapsed = RelationRow {
        id: RelationId::new("r-org-vera-member").expect("valid"),
        subject: Subject::Principal {
            id: principal("prn-vera"),
        },
        role: RoleName::new("organization.member").expect("valid"),
        object: ResourceRef::new(
            Scope::Organization(org(HARBOR)),
            ResourceKind::new("organization").expect("valid"),
            dure_team::id::ResourceId::new(HARBOR).expect("valid"),
        ),
        condition: Condition {
            expires_at_ms: Some(NOW - 1),
            ..Condition::default()
        },
    };
    world.host.policy_facts().add_row(lapsed);
    assert_eq!(
        world.run("prn-theo", add("plans", "prn-vera")),
        Ok(Reply::Done)
    );
    // She is added as what she is now: reading only.
    assert_eq!(reads(&world, "prn-vera", "plans"), Ok(1));
    let hello = world.message("plans", None, "hello", &[]);
    assert_eq!(world.run("prn-vera", hello), Err(denied_reading()));
}

/// A place that ran out is none, though its row is still stored.
#[test]
fn someone_whose_place_in_the_channel_ran_out_is_added_again() {
    use support::world::member_row;

    let mut world = private();
    let mut lapsed = member_row("r-zoe-plans", "prn-zoe", "plans");
    lapsed.condition.expires_at_ms = Some(NOW);
    world.host.policy_facts().add_row(lapsed);
    assert_eq!(reads(&world, "prn-zoe", "plans"), Err(denied_reading()));
    for writes in [true, false] {
        let written = world.host.written();
        assert_eq!(
            world.run("prn-theo", add("plans", "prn-zoe")),
            Ok(Reply::Done)
        );
        assert_eq!(world.host.written() > written, writes);
        assert_eq!(reads(&world, "prn-zoe", "plans"), Ok(1));
    }
}

#[test]
fn whoever_leaves_reads_no_more_whatever_put_them_there() {
    let mut world = private();
    // Theo is a member of the private channel. He was a viewer of the
    // organization once and was put here as one: that row is still his.
    let earlier = support::world::row_on(
        "r-plans-theo-viewer",
        &principal("prn-theo"),
        "conversation.viewer",
        "plans",
    );
    world.host.policy_facts().add_row(earlier);
    assert_eq!(reads(&world, "prn-theo", "plans"), Ok(1));
    let leave = Command::Leave {
        conversation: conversation("plans"),
    };
    assert_eq!(world.run("prn-theo", leave), Ok(Reply::Done));
    // Both rows are gone: having left, he does not go on reading.
    assert_eq!(reads(&world, "prn-theo", "plans"), Err(denied_reading()));
}
