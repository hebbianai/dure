//! The tree of agents, read through the home's port: who manages whom
//! narrows what an agent may do and never widens it.

mod support;

use dure_team::conversation::Visibility;
use dure_team::home::{HomeAgent, HomeRefusal, act};
use dure_team::host::{Command, Refusal, Reply};
use dure_team::id::PrincipalId;
use dure_team::memory::LinkRefusal;
use dure_team::policy::{DenyReason, MAX_MANAGERS};
use support::world::{HARBOR, NOW, World, agent, conversation, org};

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

fn seat(agent: &PrincipalId, managers: &[&PrincipalId], with_managers: bool) -> Command {
    Command::SeatAgent {
        conversation: conversation("plans"),
        agent: agent.clone(),
        managers: managers.iter().map(|manager| (*manager).clone()).collect(),
        with_managers,
    }
}

#[test]
fn a_backend_names_the_agents_above_an_agent_nearest_first() {
    let Tree {
        world,
        lead,
        reviewer,
        checker,
    } = tree();
    let chain = |name: &str| {
        act(&world.mina_home, &agent(name), &org(HARBOR)).map(|acting| acting.managers)
    };

    assert_eq!(chain("lead"), Ok(vec![]));
    assert_eq!(chain("reviewer"), Ok(vec![lead.clone()]));
    assert_eq!(chain("checker"), Ok(vec![reviewer, lead]));
    assert_eq!(
        act(&world.mina_home, &agent("checker"), &org(HARBOR)).map(|acting| acting.agent),
        Ok(checker)
    );
}

#[test]
fn a_link_that_loops_runs_too_deep_or_leaves_the_organization_is_handled_safely() {
    let Tree {
        mut world, lead, ..
    } = tree();
    let managed_by = |manager: &str, organization: &str| HomeAgent {
        organization: org(organization),
        manager: Some(agent(manager)),
        skips_prompts: false,
    };

    // A loop refuses: nobody is above itself.
    world
        .mina_home
        .set_agent(agent("lead"), managed_by("checker", HARBOR));
    assert_eq!(
        act(&world.mina_home, &agent("checker"), &org(HARBOR)),
        Err(HomeRefusal::ManagerChain)
    );
    world.mina_home.set_agent(
        agent("lead"),
        HomeAgent {
            manager: None,
            ..managed_by("lead", HARBOR)
        },
    );

    // A manager in another organization is no manager here: the chain ends
    // below it, and nothing of that organization is named.
    world.mina_home.set_agent(
        agent("outside"),
        HomeAgent {
            manager: None,
            ..managed_by("lead", "org-elsewhere")
        },
    );
    world
        .mina_home
        .set_agent(agent("lead"), managed_by("outside", HARBOR));
    let acting = act(&world.mina_home, &agent("reviewer"), &org(HARBOR)).expect("acts");
    assert_eq!(acting.managers, vec![lead]);

    // An agent acts only in its own organization.
    assert_eq!(
        act(&world.mina_home, &agent("outside"), &org(HARBOR)),
        Err(HomeRefusal::WrongOrganization)
    );
    assert_eq!(
        act(&world.mina_home, &agent("nobody"), &org(HARBOR)),
        Err(HomeRefusal::UnknownAgent)
    );

    // A manager with no principal in the organization yet stops the agent
    // below it: it cannot be shown to be allowed.
    world
        .mina_home
        .set_agent(agent("lead"), managed_by("unregistered", HARBOR));
    world.mina_home.set_agent(
        agent("unregistered"),
        HomeAgent {
            manager: None,
            ..managed_by("lead", HARBOR)
        },
    );
    assert_eq!(
        act(&world.mina_home, &agent("reviewer"), &org(HARBOR)),
        Err(HomeRefusal::NotRegistered)
    );
}

#[test]
fn a_chain_deeper_than_a_tree_may_be_refuses() {
    let mut world = World::harbor();
    world.register("prn-mina", "a0", None);
    for depth in 1..=MAX_MANAGERS + 1 {
        let above = format!("a{}", depth - 1);
        world.register("prn-mina", &format!("a{depth}"), Some(&above));
    }
    let deepest = format!("a{}", MAX_MANAGERS + 1);

    assert!(
        act(
            &world.mina_home,
            &agent(&format!("a{MAX_MANAGERS}")),
            &org(HARBOR)
        )
        .is_ok()
    );
    assert_eq!(
        act(&world.mina_home, &agent(&deepest), &org(HARBOR)),
        Err(HomeRefusal::ManagerChain)
    );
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
        world.run("prn-mina", seat(&checker, &[&reviewer, &lead], false)),
        Err(Refusal::ManagerNotSeated)
    );
    assert!(
        world
            .host
            .rows()
            .iter()
            .all(|row| row.role.as_str() != "agent.seat")
    );
    // With its chain, in one step.
    assert_eq!(
        world.run("prn-mina", seat(&checker, &[&reviewer, &lead], true)),
        Ok(Reply::Done)
    );
    let seated: Vec<_> = world
        .host
        .rows()
        .iter()
        .filter(|row| row.role.as_str() == "agent.seat")
        .map(|row| row.id.clone())
        .collect();
    assert_eq!(seated.len(), 3);
    // Seating one that is seated writes nothing more.
    assert_eq!(
        world.run("prn-mina", seat(&reviewer, &[&lead], false)),
        Ok(Reply::Done)
    );
    assert_eq!(
        world
            .host
            .rows()
            .iter()
            .filter(|row| row.role.as_str() == "agent.seat")
            .count(),
        3
    );

    // A manager named twice is seated once.
    let unseat = |agent: &PrincipalId| Command::UnseatAgent {
        conversation: conversation("plans"),
        agent: agent.clone(),
    };
    for seated in [&checker, &reviewer, &lead] {
        world.run("prn-mina", unseat(seated)).expect("unseated");
    }
    assert_eq!(
        world.run("prn-mina", seat(&reviewer, &[&lead, &lead], true)),
        Ok(Reply::Done)
    );
    assert_eq!(
        world
            .host
            .rows()
            .iter()
            .filter(|row| row.role.as_str() == "agent.seat")
            .count(),
        2
    );

    let many: Vec<&PrincipalId> = std::iter::repeat_n(&lead, MAX_MANAGERS + 1).collect();
    assert_eq!(
        world.run("prn-mina", seat(&checker, &many, true)),
        Err(Refusal::TooManyManagers)
    );
}

#[test]
fn nobody_seats_an_agent_that_is_not_theirs() {
    let Tree {
        mut world, lead, ..
    } = tree();
    world.channel("prn-theo", "theos", Visibility::Private);
    let seat = Command::SeatAgent {
        conversation: conversation("theos"),
        agent: lead.clone(),
        managers: Vec::new(),
        with_managers: false,
    };
    assert_eq!(
        world.run("prn-theo", seat),
        Err(Refusal::Denied(DenyReason::Reserved))
    );

    // Nor does an owner seat her agent where she is not a member herself.
    let seat = Command::SeatAgent {
        conversation: conversation("theos"),
        agent: lead,
        managers: Vec::new(),
        with_managers: false,
    };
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
        reviewer,
        checker,
    } = tree();
    world
        .run("prn-mina", seat(&checker, &[&reviewer, &lead], true))
        .expect("seated with its chain");
    let post = |world: &mut World, name: &str| {
        let command = world.message("plans", None, "a note", &[]);
        world.link("prn-mina").as_agent(&agent(name), &command, NOW)
    };
    assert!(post(&mut world, "checker").is_ok());

    // The lead is taken out of the channel. It can no longer post there,
    // and neither can anything it manages, however deep.
    let unseat = Command::UnseatAgent {
        conversation: conversation("plans"),
        agent: lead,
    };
    assert_eq!(world.run("prn-mina", unseat), Ok(Reply::Done));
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
