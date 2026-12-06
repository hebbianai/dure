//! The tree of agents, read through the home's port and published to the
//! host: who manages whom narrows what an agent may do and never widens it.

mod support;

use dure_team::conversation::{DeliveryState, Visibility};
use dure_team::home::{HomeAgent, HomeRefusal, chain};
use dure_team::host::{Command, HostFacts, Refusal, Reply};
use dure_team::id::PrincipalId;
use dure_team::memory::LinkRefusal;
use dure_team::policy::{DenyReason, MAX_MANAGERS};
use support::world::{HARBOR, NOW, World, agent, caller_at, conversation, org};

/// Harbor with `lead` managing `reviewer`, which manages `checker`, all
/// Mina's, and one private channel of hers.
struct Tree {
    world: World,
    lead: PrincipalId,
    reviewer: PrincipalId,
    checker: PrincipalId,
}

fn tree() -> Tree {
    let mut world = World::harbor();
    world.channel("prn-mina", "plans", Visibility::Private);
    let lead = world.register("prn-mina", "lead", None);
    let reviewer = world.register("prn-mina", "reviewer", Some("lead"));
    let checker = world.register("prn-mina", "checker", Some("reviewer"));
    Tree {
        world,
        lead,
        reviewer,
        checker,
    }
}

fn seat(agent: &PrincipalId, with_managers: bool) -> Command {
    Command::SeatAgent {
        conversation: conversation("plans"),
        agent: agent.clone(),
        with_managers,
    }
}

fn unseat(agent: &PrincipalId) -> Command {
    Command::UnseatAgent {
        conversation: conversation("plans"),
        agent: agent.clone(),
    }
}

fn seats(world: &World) -> usize {
    world
        .host
        .rows()
        .iter()
        .filter(|row| row.role.as_str() == "agent.seat")
        .count()
}

fn managed_by(manager: &str, organization: &str) -> HomeAgent {
    HomeAgent {
        organization: org(organization),
        manager: Some(agent(manager)),
        skips_prompts: false,
    }
}

fn unmanaged(organization: &str) -> HomeAgent {
    HomeAgent {
        organization: org(organization),
        manager: None,
        skips_prompts: false,
    }
}

#[test]
fn a_backend_reads_the_agents_above_an_agent_nearest_first_and_tells_the_host() {
    let Tree {
        world,
        lead,
        reviewer,
        checker,
    } = tree();
    let read = |name: &str| chain(&world.mina_home, &agent(name), &org(HARBOR));

    assert_eq!(read("lead"), Ok(vec![]));
    assert_eq!(read("reviewer"), Ok(vec![lead.clone()]));
    assert_eq!(read("checker"), Ok(vec![reviewer.clone(), lead.clone()]));
    // Registering each agent published its chain: the host holds it.
    assert_eq!(world.host.managers(&lead), vec![]);
    assert_eq!(world.host.managers(&reviewer), vec![lead.clone()]);
    assert_eq!(world.host.managers(&checker), vec![reviewer, lead]);
}

#[test]
fn a_link_that_loops_runs_too_deep_or_leaves_the_organization_is_handled_safely() {
    let Tree {
        mut world, lead, ..
    } = tree();
    let read = |world: &World, name: &str| chain(&world.mina_home, &agent(name), &org(HARBOR));

    // A loop refuses: nobody is above itself.
    world
        .mina_home
        .set_agent(agent("lead"), managed_by("checker", HARBOR));
    assert_eq!(read(&world, "checker"), Err(HomeRefusal::ManagerChain));
    world.mina_home.set_agent(agent("lead"), unmanaged(HARBOR));

    // A manager in another organization is no manager here: the chain ends
    // below it, and nothing of that organization is named.
    world
        .mina_home
        .set_agent(agent("outside"), unmanaged("org-elsewhere"));
    world
        .mina_home
        .set_agent(agent("lead"), managed_by("outside", HARBOR));
    assert_eq!(read(&world, "reviewer"), Ok(vec![lead]));

    // An agent has a chain only in its own organization.
    assert_eq!(read(&world, "outside"), Err(HomeRefusal::WrongOrganization));
    assert_eq!(read(&world, "nobody"), Err(HomeRefusal::UnknownAgent));

    // A manager with no principal in the organization yet stops the chain
    // from being read: it cannot be shown to be allowed.
    world
        .mina_home
        .set_agent(agent("unregistered"), unmanaged(HARBOR));
    world
        .mina_home
        .set_agent(agent("lead"), managed_by("unregistered", HARBOR));
    assert_eq!(read(&world, "reviewer"), Err(HomeRefusal::NotRegistered));
}

#[test]
fn a_chain_deeper_than_a_tree_may_be_refuses() {
    let mut world = World::harbor();
    world.register("prn-mina", "a0", None);
    for depth in 1..=MAX_MANAGERS {
        let above = format!("a{}", depth - 1);
        world.register("prn-mina", &format!("a{depth}"), Some(&above));
    }
    // One more level than a tree may have. Its backend cannot read a chain
    // for it, so it publishes none.
    let deepest = format!("a{}", MAX_MANAGERS + 1);
    let above = format!("a{MAX_MANAGERS}");
    world
        .mina_home
        .set_agent(agent(&deepest), managed_by(&above, HARBOR));

    assert!(chain(&world.mina_home, &agent(&above), &org(HARBOR)).is_ok());
    assert_eq!(
        chain(&world.mina_home, &agent(&deepest), &org(HARBOR)),
        Err(HomeRefusal::ManagerChain)
    );
}

#[test]
fn only_an_agent_s_own_backend_says_who_manages_it_and_names_only_its_owner_s_agents() {
    let Tree {
        mut world,
        lead,
        reviewer,
        checker,
    } = tree();
    let bot = world.register("prn-theo", "bot", None);
    let set = |agent: &PrincipalId, managers: &[&PrincipalId]| Command::SetManagers {
        agent: agent.clone(),
        managers: managers.iter().map(|manager| (*manager).clone()).collect(),
    };
    let mina = caller_at("prn-mina", "home-mina");
    let theo = caller_at("prn-theo", "home-theo");

    // Theo's backend does not say who manages Mina's agent, nor does Mina
    // from anywhere but the backend it runs on.
    let cleared = set(&checker, &[]);
    assert_eq!(
        world.host.run(&world.policy, &theo, &cleared),
        Err(Refusal::Denied(DenyReason::Reserved))
    );
    assert_eq!(world.run("prn-mina", cleared), Err(Refusal::WrongHome));

    // A manager is another agent of the same owner, named once.
    for wrong in [vec![&bot], vec![&checker], vec![&lead, &lead]] {
        assert_eq!(
            world.host.run(&world.policy, &mina, &set(&checker, &wrong)),
            Err(Refusal::NotAManager),
            "{wrong:?}"
        );
    }
    let person = support::world::principal("prn-theo");
    assert_eq!(
        world
            .host
            .run(&world.policy, &mina, &set(&checker, &[&person])),
        Err(Refusal::NotAManager)
    );
    let many: Vec<&PrincipalId> = std::iter::repeat_n(&lead, MAX_MANAGERS + 1).collect();
    assert_eq!(
        world.host.run(&world.policy, &mina, &set(&checker, &many)),
        Err(Refusal::TooManyManagers)
    );
    // Nothing above changed what the host holds.
    assert_eq!(
        world.host.managers(&checker),
        vec![reviewer.clone(), lead.clone()]
    );
    // When a link changes at home, the backend publishes the chain again.
    world
        .mina_home
        .set_agent(agent("checker"), managed_by("lead", HARBOR));
    assert_eq!(
        world.link("prn-mina").publish_chain(&agent("checker"), NOW),
        Ok(Reply::Done)
    );
    assert_eq!(world.host.managers(&checker), vec![lead]);
}

#[test]
fn an_agent_is_seated_beside_every_agent_that_manages_it() {
    let Tree {
        mut world,
        lead,
        reviewer,
        checker,
    } = tree();

    // Alone, below managers who are not there: refused, and nothing is
    // written.
    assert_eq!(
        world.run("prn-mina", seat(&checker, false)),
        Err(Refusal::ManagerNotSeated)
    );
    assert_eq!(seats(&world), 0);
    // With its chain, in one step. The chain is the host's own record of
    // what the agent's backend published: the command names none.
    assert_eq!(world.run("prn-mina", seat(&checker, true)), Ok(Reply::Done));
    assert_eq!(seats(&world), 3);
    // Seating one that is seated writes nothing more.
    assert_eq!(
        world.run("prn-mina", seat(&reviewer, false)),
        Ok(Reply::Done)
    );
    assert_eq!(seats(&world), 3);

    for seated in [&checker, &reviewer, &lead] {
        world.run("prn-mina", unseat(seated)).expect("unseated");
    }
    assert_eq!(
        world.run("prn-mina", seat(&reviewer, true)),
        Ok(Reply::Done)
    );
    assert_eq!(seats(&world), 2);
}

#[test]
fn nobody_seats_an_agent_that_is_not_theirs() {
    let Tree {
        mut world, lead, ..
    } = tree();
    world.channel("prn-theo", "theos", Visibility::Private);
    let seat = Command::SeatAgent {
        conversation: conversation("theos"),
        agent: lead,
        with_managers: false,
    };

    assert_eq!(
        world.run("prn-theo", seat.clone()),
        Err(Refusal::Denied(DenyReason::Reserved))
    );
    // Nor does an owner seat her agent where she is not a member herself.
    assert_eq!(
        world.run("prn-mina", seat),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
}

#[test]
fn an_agent_reaches_no_further_than_the_agents_above_it() {
    let Tree {
        mut world,
        lead,
        checker,
        ..
    } = tree();
    world
        .run("prn-mina", seat(&checker, true))
        .expect("seated with its chain");
    let post = |world: &mut World, name: &str| {
        let command = world.message("plans", None, "a note", &[]);
        world.link("prn-mina").as_agent(&agent(name), &command, NOW)
    };
    assert!(post(&mut world, "checker").is_ok());

    // The lead is taken out of the channel. It can no longer post there,
    // and neither can anything it manages, however deep.
    assert_eq!(world.run("prn-mina", unseat(&lead)), Ok(Reply::Done));
    assert_eq!(
        post(&mut world, "lead"),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::NoGrant)))
    );
    for below in ["reviewer", "checker"] {
        assert_eq!(
            post(&mut world, below),
            Err(LinkRefusal::Host(Refusal::Denied(
                DenyReason::ManagerCeiling
            ))),
            "{below}"
        );
    }
}

#[test]
fn unseating_a_manager_closes_what_is_below_it_to_mentions_and_deliveries() {
    let Tree {
        mut world,
        lead,
        checker,
        ..
    } = tree();
    world
        .run("prn-mina", seat(&checker, true))
        .expect("seated with its chain");
    // A mention of the checker is on its way when the lead is unseated.
    let seq = world.post("prn-mina", "plans", None, "checker, look", &[&checker]);
    assert_eq!(world.run("prn-mina", unseat(&lead)), Ok(Reply::Done));

    // It is withdrawn where it would leave, though the checker's own seat
    // is untouched: the checker no longer reads a channel its manager is
    // not in.
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    let states: Vec<_> = world
        .host
        .deliveries()
        .map(|delivery| (delivery.seq, delivery.state))
        .collect();
    assert_eq!(states, [(seq, DeliveryState::Cancelled)]);
    // And it can no longer be mentioned there at all.
    let again = world.message("plans", None, "checker?", &[&checker]);
    assert_eq!(world.run("prn-mina", again), Err(Refusal::MentionOutside));
    // Seated again, the lead opens the way.
    world.run("prn-mina", seat(&lead, false)).expect("seated");
    let third = world.post("prn-mina", "plans", None, "checker, now?", &[&checker]);
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    assert_eq!(third, seq + 1);
}
