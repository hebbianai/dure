//! The tree of agents, read through the home's port and published to the
//! host: who manages whom narrows what an agent may do and never widens it.

mod support;

use dure_team::conversation::{DeliveryState, Visibility};
use dure_team::home::{HomeAgent, HomeRefusal, chain};
use dure_team::host::{Command, HostFacts, Refusal, Reply};
use dure_team::id::PrincipalId;
use dure_team::memory::LinkRefusal;
use dure_team::policy::{Attested, DenyReason, MAX_MANAGERS};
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
    // Nor does an agent with no principal there act there.
    assert_eq!(
        dure_team::home::act(&world.mina_home, &agent("unregistered"), &org(HARBOR)),
        Err(HomeRefusal::NotRegistered)
    );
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

    // And only its owner takes an agent out of where it is seated.
    let lead = world.mina_home_principal("lead");
    world
        .run("prn-mina", self::seat(&lead, false))
        .expect("seated");
    assert_eq!(
        world.run("prn-theo", unseat(&lead)),
        Err(Refusal::Denied(DenyReason::Reserved))
    );
    assert_eq!(seats(&world), 1);
}

/// One agent stands once: an agent someone else has here is not made anew
/// for another person whose backend names it, so no mention wakes it twice.
#[test]
fn an_agent_another_person_has_here_is_not_registered_for_them() {
    let Tree {
        mut world, lead, ..
    } = tree();
    let register = Command::RegisterAgent {
        agent: agent("lead"),
        managers: Vec::new(),
    };
    let before = world.host.written();
    let theo = caller_at("prn-theo", "home-mina");
    assert_eq!(
        world.host.run(&world.policy, &theo, &register),
        Err(Refusal::Denied(DenyReason::Reserved))
    );
    assert_eq!(world.host.written(), before);
    let at = support::world::home("home-mina");
    assert_eq!(world.host.agent_principal(&at, &agent("lead")), Some(lead));
}

#[test]
fn only_a_member_on_a_device_of_the_organization_registers_an_agent() {
    let mut world = World::harbor();
    let register = Command::RegisterAgent {
        agent: agent("helper"),
        managers: Vec::new(),
    };
    let run = |world: &mut World, caller: &dure_team::host::Caller| {
        world.host.run(&world.policy, caller, &register)
    };

    // A viewer registers no agent.
    let viewer = caller_at("prn-vera", "home-vera");
    assert_eq!(
        run(&mut world, &viewer),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    // Nor does a member from a device that holds no key of the organization.
    let unattested = dure_team::host::Caller {
        context: dure_team::policy::Context {
            now_ms: NOW,
            attested: Attested::No,
        },
        ..caller_at("prn-theo", "home-theo")
    };
    assert_eq!(
        run(&mut world, &unattested),
        Err(Refusal::Denied(DenyReason::NeedsAttestation))
    );
    let member = caller_at("prn-theo", "home-theo");
    assert!(matches!(run(&mut world, &member), Ok(Reply::Agent { .. })));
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

#[test]
fn an_agent_is_never_known_without_the_agents_above_it() {
    let Tree {
        mut world,
        lead,
        reviewer,
        ..
    } = tree();
    let bot = world.register("prn-theo", "bot", None);
    let mina = caller_at("prn-mina", "home-mina");
    let register = |name: &str, managers: &[&PrincipalId]| Command::RegisterAgent {
        agent: agent(name),
        managers: managers.iter().map(|manager| (*manager).clone()).collect(),
    };

    // One transition makes it known together with its chain: there is no
    // moment at which it acts under no ceiling.
    let registered = world.host.run(
        &world.policy,
        &mina,
        &register("helper", &[&reviewer, &lead]),
    );
    let Ok(Reply::Agent { principal: helper }) = registered else {
        panic!("registered: {registered:?}");
    };
    assert_eq!(
        world.host.managers(&helper),
        vec![reviewer.clone(), lead.clone()]
    );

    // A chain that names someone else's agent registers nothing at all.
    assert_eq!(
        world
            .host
            .run(&world.policy, &mina, &register("other", &[&bot])),
        Err(Refusal::NotAManager)
    );
    let at = support::world::home("home-mina");
    assert_eq!(world.host.agent_principal(&at, &agent("other")), None);

    // Registering it again as it is names the same principal and writes
    // nothing.
    let before = world.host.written();
    let again = world.host.run(
        &world.policy,
        &mina,
        &register("helper", &[&reviewer, &lead]),
    );
    assert_eq!(
        again,
        Ok(Reply::Agent {
            principal: helper.clone()
        })
    );
    assert_eq!(world.host.written(), before);
    // With another chain, it brings the chain up to date.
    assert_eq!(
        world
            .host
            .run(&world.policy, &mina, &register("helper", &[&lead])),
        Ok(Reply::Agent {
            principal: helper.clone()
        })
    );
    assert_eq!(world.host.managers(&helper), vec![lead]);
}

fn open(world: &mut World, person: &str, id: &str, with: &PrincipalId) -> Result<Reply, Refusal> {
    world.open_dm(person, id, with, "plans")
}

fn opened(id: &str) -> Result<Reply, Refusal> {
    Ok(Reply::Conversation {
        id: conversation(id),
    })
}

fn seats_in(world: &World, id: &str) -> usize {
    let rows = world.host.rows();
    let seats = rows.iter().filter(|row| row.role.as_str() == "agent.seat");
    seats
        .filter(|row| row.object.id == conversation(id))
        .count()
}

fn reached(world: &World, seq: u64, id: &str) -> Vec<(String, DeliveryState)> {
    let deliveries = world.host.deliveries();
    let there = deliveries.filter(|sent| sent.seq == seq && sent.conversation == conversation(id));
    there
        .map(|sent| (sent.agent.to_string(), sent.state))
        .collect()
}

#[test]
fn an_owner_s_direct_conversation_with_a_managed_agent_delivers() {
    let Tree {
        mut world,
        lead,
        checker,
        ..
    } = tree();
    world
        .run("prn-mina", seat(&checker, true))
        .expect("seated with its chain");
    assert_eq!(
        open(&mut world, "prn-mina", "dm-checker", &checker),
        opened("dm-checker")
    );

    // The agents that manage it are seated beside it, since it reads
    // nothing they cannot. They are no party to the conversation.
    let dm = world
        .host
        .conversation(&conversation("dm-checker"))
        .expect("opened");
    let mina = support::world::principal("prn-mina");
    assert_eq!(
        dm.parties,
        Some(dure_team::conversation::dm_parties(&mina, &checker))
    );
    assert_eq!(seats_in(&world, "dm-checker"), 3);

    // What Mina says there reaches the checker, and only the checker.
    let seq = world.post("prn-mina", "dm-checker", None, "what did you find?", &[]);
    let inbox = world.link("prn-mina").deliver(NOW);
    assert_eq!(
        inbox
            .iter()
            .map(|item| item.agent.as_str())
            .collect::<Vec<_>>(),
        ["checker"]
    );
    assert_eq!(
        reached(&world, seq, "dm-checker"),
        [("checker".into(), DeliveryState::Taken)]
    );
    // And the checker answers her there.
    world.turn_starts(
        "prn-mina",
        "checker",
        dure_team::home::TurnCause::Unattributed,
    );
    let answer = world.message("dm-checker", None, "two things", &[]);
    let answered = world
        .link("prn-mina")
        .as_agent(&agent("checker"), &answer, NOW);
    assert_eq!(
        answered,
        Ok(Reply::Posted {
            seq: seq + 1,
            not_delivered: Vec::new(),
        })
    );
    assert!(reached(&world, seq + 1, "dm-checker").is_empty());

    // A manager seated there is not reached through it: a direct
    // conversation names its two parties and nobody else.
    let named = world.message("dm-checker", None, "lead, see this", &[&lead]);
    assert_eq!(world.run("prn-mina", named), Err(Refusal::MentionOutside));
    let party = world.message("dm-checker", None, "checker, again", &[&checker]);
    assert_eq!(
        world.run("prn-mina", party),
        Ok(Reply::Posted {
            seq: seq + 2,
            not_delivered: Vec::new(),
        })
    );
}

#[test]
fn a_direct_conversation_with_a_manager_is_never_the_one_it_sits_in_for_another() {
    let Tree {
        mut world,
        lead,
        checker,
        ..
    } = tree();
    world
        .run("prn-mina", seat(&checker, true))
        .expect("seated with its chain");
    open(&mut world, "prn-mina", "dm-checker", &checker).expect("opened");

    // The lead sits in the checker's conversation as a manager. Mina's own
    // conversation with the lead is another one, with the lead as a party.
    assert_eq!(
        open(&mut world, "prn-mina", "dm-lead", &lead),
        opened("dm-lead")
    );
    let dm = world
        .host
        .conversation(&conversation("dm-lead"))
        .expect("opened");
    let mina = support::world::principal("prn-mina");
    assert_eq!(
        dm.parties,
        Some(dure_team::conversation::dm_parties(&mina, &lead))
    );
    // Each is found again by its own pair.
    assert_eq!(
        open(&mut world, "prn-mina", "dm-again", &checker),
        opened("dm-checker")
    );
    assert_eq!(
        open(&mut world, "prn-mina", "dm-again", &lead),
        opened("dm-lead")
    );

    // What she says to the lead reaches the lead, not the checker, and the
    // other way round.
    let to_lead = world.post("prn-mina", "dm-lead", None, "plan?", &[]);
    assert_eq!(
        reached(&world, to_lead, "dm-lead"),
        [("lead".into(), DeliveryState::Pending)]
    );
    let to_checker = world.post("prn-mina", "dm-checker", None, "check?", &[]);
    assert_eq!(
        reached(&world, to_checker, "dm-checker"),
        [("checker".into(), DeliveryState::Pending)]
    );
}

#[test]
fn opening_a_direct_conversation_again_seats_whoever_manages_the_agent_now() {
    let Tree {
        mut world, checker, ..
    } = tree();
    world
        .run("prn-mina", seat(&checker, true))
        .expect("seated with its chain");
    open(&mut world, "prn-mina", "dm-checker", &checker).expect("opened");
    assert_eq!(seats_in(&world, "dm-checker"), 3);

    // The lead gets a manager of its own, and the backend publishes the
    // chain of everything below it.
    world.register("prn-mina", "chief", None);
    world
        .mina_home
        .set_agent(agent("lead"), managed_by("chief", HARBOR));
    for below in ["lead", "reviewer", "checker"] {
        world
            .link("prn-mina")
            .publish_chain(&agent(below), NOW)
            .expect("published");
    }
    // The chain only narrows: until the new manager is seated beside it,
    // the checker is not reached in its own conversation.
    let closed = world.post("prn-mina", "dm-checker", None, "there?", &[]);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    assert_eq!(
        reached(&world, closed, "dm-checker"),
        [("checker".into(), DeliveryState::Cancelled)]
    );

    // Opening the conversation again seats whoever manages it now.
    assert_eq!(
        open(&mut world, "prn-mina", "dm-again", &checker),
        opened("dm-checker")
    );
    assert_eq!(seats_in(&world, "dm-checker"), 4);
    world.post("prn-mina", "dm-checker", None, "and now?", &[]);
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
}
