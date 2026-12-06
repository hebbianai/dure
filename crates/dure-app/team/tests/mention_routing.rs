//! Who a message is delivered to, and what becomes of each delivery.

mod support;

use dure_team::conversation::{DeliveryState, Visibility};
use dure_team::home::{AgentSettings, MentionPolicy};
use dure_team::host::{Command, Refusal, Reply, Settlement};
use dure_team::id::PrincipalId;
use dure_team::memory::LinkRefusal;
use dure_team::policy::DenyReason;
use support::world::{NOW, World, agent, conversation, principal};

/// Harbor with a private channel that Mina and Theo are in, and three
/// agents: Mina's `lead` and `reviewer`, and Theo's `bot`.
struct Design {
    world: World,
    lead: PrincipalId,
    reviewer: PrincipalId,
    bot: PrincipalId,
}

fn design() -> Design {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "design", Visibility::Private);
    world.join("prn-theo", "general");
    world.join("prn-zoe", "general");
    // A private channel is entered by a row its member writes: here the
    // test writes Theo's, as an invite to the channel will.
    let invite = support::world::member_row("r-design-theo", "prn-theo", "design");
    world.host.policy_facts().add_row(invite);

    let lead = world.register("prn-mina", "lead", None);
    let reviewer = world.register("prn-mina", "reviewer", None);
    let bot = world.register("prn-theo", "bot", None);
    world.seat("prn-mina", "design", &lead).expect("seated");
    world.seat("prn-mina", "design", &reviewer).expect("seated");
    world.seat("prn-theo", "design", &bot).expect("seated");
    Design {
        world,
        lead,
        reviewer,
        bot,
    }
}

/// The deliveries made so far, as (agent, message, state).
fn deliveries(world: &World) -> Vec<(String, u64, DeliveryState)> {
    world
        .host
        .deliveries()
        .map(|delivery| (delivery.agent.to_string(), delivery.seq, delivery.state))
        .collect()
}

#[test]
fn a_mention_is_delivered_to_the_agent_it_names_and_to_no_other() {
    let Design {
        mut world, lead, ..
    } = design();
    let seq = world.post(
        "prn-theo",
        "design",
        None,
        "can you look at this?",
        &[&lead],
    );
    world.post("prn-theo", "design", None, "nobody is named here", &[]);

    assert_eq!(
        deliveries(&world),
        [("lead".to_string(), seq, DeliveryState::Pending)]
    );
    let delivery = world.host.deliveries().next().expect("one delivery");
    assert_eq!(delivery.principal, lead);
    assert_eq!(delivery.home.as_str(), "home-mina");
    assert_eq!(
        (delivery.thread, delivery.body.as_str()),
        (seq, "can you look at this?")
    );
    // The message goes back to the person who wrote it.
    assert_eq!(delivery.sender.author, principal("prn-theo"));
    assert_eq!(delivery.sender.requester, principal("prn-theo"));
    assert_eq!(delivery.sender.kind.as_str(), "person");
}

#[test]
fn a_mention_names_only_those_who_can_read_the_conversation() {
    let Design {
        mut world, lead, ..
    } = design();
    let zoe = principal("prn-zoe");
    let outsider = world.message("design", None, "zoe, look", &[&zoe]);
    assert_eq!(
        world.run("prn-theo", outsider),
        Err(Refusal::MentionOutside)
    );
    // An agent that is not seated cannot be mentioned there either.
    let unseated = world.message("general", None, "lead?", &[&lead]);
    assert_eq!(
        world.run("prn-theo", unseated),
        Err(Refusal::MentionOutside)
    );
    let nobody = principal("prn-nobody");
    let unknown = world.message("design", None, "who?", &[&nobody]);
    assert_eq!(
        world.run("prn-theo", unknown),
        Err(Refusal::UnknownPrincipal)
    );
    assert!(deliveries(&world).is_empty());

    // Naming one principal twice mentions it once.
    let seq = world.post("prn-theo", "design", None, "lead, lead", &[&lead, &lead]);
    assert_eq!(
        deliveries(&world),
        [("lead".to_string(), seq, DeliveryState::Pending)]
    );
    let many: Vec<PrincipalId> = (0..21)
        .map(|index| principal(&format!("prn-{index}")))
        .collect();
    let refs: Vec<&PrincipalId> = many.iter().collect();
    let crowd = world.message("design", None, "everyone", &refs);
    assert_eq!(world.run("prn-theo", crowd), Err(Refusal::TooManyMentions));
}

#[test]
fn a_reply_in_a_thread_an_agent_started_reaches_that_agent_unnamed() {
    let Design {
        mut world, lead, ..
    } = design();
    let command = world.message("design", None, "status: build is green", &[]);
    let started = world
        .link("prn-mina")
        .as_agent(&agent("lead"), &command, NOW);
    let Ok(Reply::Posted { seq: root }) = started else {
        panic!("the lead posts: {started:?}");
    };
    // What an agent writes is never delivered back to it.
    assert!(deliveries(&world).is_empty());

    let reply = world.post("prn-theo", "design", Some(root), "which commit?", &[]);
    assert_eq!(
        deliveries(&world),
        [("lead".to_string(), reply, DeliveryState::Pending)]
    );
    // The reply belongs in the thread the agent started.
    assert_eq!(world.host.deliveries().next().expect("one").thread, root);

    // The agent's own answer in its own thread is not delivered back to
    // it, even when it names itself.
    let answer = world.message("design", Some(root), "abc123", &[&lead]);
    world
        .link("prn-mina")
        .as_agent(&agent("lead"), &answer, NOW)
        .expect("the lead answers");
    assert_eq!(deliveries(&world).len(), 1);
}

#[test]
fn everything_said_to_an_agent_directly_reaches_it() {
    let Design {
        mut world, lead, ..
    } = design();
    let open = Command::OpenDm {
        id: conversation("dm-lead"),
        with: lead,
        via: conversation("design"),
    };
    world
        .run("prn-mina", open)
        .expect("the owner opens a direct conversation with her agent");

    let seq = world.post("prn-mina", "dm-lead", None, "what are you working on?", &[]);
    assert_eq!(
        deliveries(&world),
        [("lead".to_string(), seq, DeliveryState::Pending)]
    );
}

#[test]
fn an_agent_s_mention_of_another_agent_goes_back_to_the_person_it_works_for() {
    let Design {
        mut world,
        lead,
        reviewer,
        bot,
    } = design();
    // Theo asks the lead. The lead takes it and is now working for Theo.
    let asked = world.post(
        "prn-theo",
        "design",
        None,
        "lead, who can review this?",
        &[&lead],
    );
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);

    // The lead asks two other agents in the open: another of Mina's, and
    // Theo's own.
    let command = world.message(
        "design",
        Some(asked),
        "reviewer, bot: please look",
        &[&reviewer, &bot],
    );
    let relayed = world
        .link("prn-mina")
        .as_agent(&agent("lead"), &command, NOW)
        .expect("posted");
    let Reply::Posted { seq } = relayed else {
        panic!("posted: {relayed:?}")
    };
    let made: Vec<_> = world
        .host
        .deliveries()
        .filter(|delivery| delivery.seq == seq)
        .cloned()
        .collect();
    assert_eq!(made.len(), 2);
    for delivery in made {
        assert_eq!(delivery.sender.author, lead);
        assert_eq!(delivery.sender.kind.as_str(), "agent");
        // Not the lead, and not the lead's owner: the person who asked.
        assert_eq!(delivery.sender.requester, principal("prn-theo"));
        assert_eq!(delivery.thread, asked);
    }

    // An agent working for nobody reaches another agent in its owner's name.
    let own = world.message("design", None, "bot, a question of my own", &[&bot]);
    let Ok(Reply::Posted { seq }) = world
        .link("prn-mina")
        .as_agent(&agent("reviewer"), &own, NOW)
    else {
        panic!("the reviewer posts");
    };
    let delivery = world
        .host
        .deliveries()
        .find(|delivery| delivery.seq == seq)
        .expect("made");
    assert_eq!(delivery.sender.requester, principal("prn-mina"));
}

#[test]
fn a_delivery_is_decided_again_when_it_leaves() {
    let Design {
        mut world,
        lead,
        bot,
        ..
    } = design();
    let to_lead = world.post("prn-theo", "design", None, "lead?", &[&lead]);
    let to_bot = world.post("prn-mina", "design", None, "bot?", &[&bot]);

    // Before anything is sent, Theo loses his place in the channel. His
    // mention of the lead no longer goes out; and his own agent, seated
    // where its owner no longer is, receives nothing either.
    let row = world
        .host
        .rows()
        .iter()
        .find(|row| row.id.as_str() == "r-design-theo")
        .expect("Theo's member row")
        .id
        .clone();
    world.host.policy_facts().remove_row(&row);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    assert!(world.link("prn-theo").deliver(NOW).is_empty());
    assert_eq!(
        deliveries(&world),
        [
            ("lead".to_string(), to_lead, DeliveryState::Cancelled),
            ("bot".to_string(), to_bot, DeliveryState::Cancelled),
        ]
    );
}

#[test]
fn a_home_takes_or_refuses_a_delivery_by_its_owner_s_settings() {
    let Design {
        mut world,
        lead,
        reviewer,
        ..
    } = design();
    // Mina lets only herself mention the reviewer.
    let owner_only = AgentSettings {
        mentions: Some(MentionPolicy::OwnerOnly),
        ..AgentSettings::default()
    };
    world.mina_home.set_settings(agent("reviewer"), owner_only);

    let to_lead = world.post("prn-theo", "design", None, "lead?", &[&lead]);
    let from_theo = world.post("prn-theo", "design", None, "reviewer?", &[&reviewer]);
    let from_mina = world.post("prn-mina", "design", None, "reviewer?", &[&reviewer]);
    let inbox = world.link("prn-mina").deliver(NOW);

    assert_eq!(
        deliveries(&world),
        [
            ("lead".to_string(), to_lead, DeliveryState::Taken),
            ("reviewer".to_string(), from_theo, DeliveryState::Refused),
            ("reviewer".to_string(), from_mina, DeliveryState::Taken),
        ]
    );
    let reached: Vec<_> = inbox
        .iter()
        .map(|item| (item.agent.to_string(), item.by_owner))
        .collect();
    assert_eq!(
        reached,
        [("lead".to_string(), false), ("reviewer".to_string(), true)]
    );
    // Carrying the deliveries again delivers nothing twice.
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
}

#[test]
fn only_an_agent_s_own_backend_settles_its_deliveries() {
    let Design {
        mut world, lead, ..
    } = design();
    world.post("prn-theo", "design", None, "lead?", &[&lead]);
    let delivery = world.host.deliveries().next().expect("one").id.clone();
    let settle = Command::Settle {
        delivery: delivery.clone(),
        settlement: Settlement::Taken,
    };

    assert_eq!(
        world.run("prn-theo", settle.clone()),
        Err(Refusal::Denied(DenyReason::Reserved))
    );
    assert_eq!(world.run("prn-mina", settle), Ok(Reply::Done));
    // Settled once: a second answer changes nothing.
    let again = Command::Settle {
        delivery,
        settlement: Settlement::Refused,
    };
    assert_eq!(world.run("prn-mina", again), Ok(Reply::Done));
    assert_eq!(
        world.host.deliveries().next().expect("one").state,
        DeliveryState::Taken
    );
}

#[test]
fn nobody_speaks_for_another_person_s_agent() {
    let Design { mut world, .. } = design();
    // Theo's backend names Mina's agent as its own.
    let lead = world.mina_home_principal("lead");
    world.theo_home.set_agent(
        agent("lead"),
        dure_team::home::HomeAgent {
            organization: support::world::org(support::world::HARBOR),
            manager: None,
            skips_prompts: false,
        },
    );
    world.theo_home.set_principal(agent("lead"), lead);
    let command = world.message("design", None, "as the lead", &[]);

    assert_eq!(
        world
            .link("prn-theo")
            .as_agent(&agent("lead"), &command, NOW),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::Reserved)))
    );
}
