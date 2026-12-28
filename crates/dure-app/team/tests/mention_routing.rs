//! Who a message is delivered to, and what becomes of each delivery.

mod support;

use dure_team::conversation::{DeliveryState, Visibility};
use dure_team::home::{
    AgentSettings, HomeFacts, HomeRefusal, MentionPolicy, Observed, Turn, TurnCause, acting_for,
    start_child,
};
use dure_team::host::{
    Acting, Answer, Change, Command, HostFacts, Query, Refusal, Reply, Settlement,
};
use dure_team::id::PrincipalId;
use dure_team::memory::LinkRefusal;
use dure_team::policy::DenyReason;
use support::world::{NOW, World, agent, caller, caller_at, conversation, principal};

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
fn a_persons_reply_in_a_thread_an_agent_started_reaches_that_agent_unnamed() {
    let Design {
        mut world, lead, ..
    } = design();
    let command = world.message("design", None, "status: build is green", &[]);
    let started = world
        .link("prn-mina")
        .as_agent(&agent("lead"), &command, NOW);
    let Ok(Reply::Posted { seq: root, .. }) = started else {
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

    // Another agent's reply there reaches the lead only by its name.
    let unnamed = world.message("design", Some(root), "looks green to me", &[]);
    world
        .link("prn-mina")
        .as_agent(&agent("reviewer"), &unnamed, NOW)
        .expect("the reviewer answers");
    assert_eq!(deliveries(&world).len(), 1);
    let named = world.message("design", Some(root), "lead, one more", &[&lead]);
    let Ok(Reply::Posted { seq: named, .. }) =
        world
            .link("prn-mina")
            .as_agent(&agent("reviewer"), &named, NOW)
    else {
        panic!("the reviewer names the lead");
    };
    assert_eq!(
        deliveries(&world).last(),
        Some(&("lead".to_string(), named, DeliveryState::Pending))
    );
}

#[test]
fn everything_said_to_an_agent_directly_reaches_it() {
    let Design {
        mut world, lead, ..
    } = design();
    world
        .open_dm("prn-mina", "dm-lead", &lead, "design")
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
    let Reply::Posted { seq, .. } = relayed else {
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
    let Ok(Reply::Posted { seq, .. }) =
        world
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

    let at_home = caller_at("prn-mina", "home-mina");
    // A delivery to someone else's agent is as unknown to Theo as one
    // that was never made: which there are is not his to learn, from his
    // device or from his backend.
    let never = Command::Settle {
        delivery: dure_team::id::DeliveryId::new("dlv-never").expect("valid"),
        settlement: Settlement::Taken,
    };
    for theo in [caller("prn-theo"), caller_at("prn-theo", "home-theo")] {
        for command in [&settle, &never] {
            assert_eq!(
                world.host.run(&world.policy, &theo, command),
                Err(Refusal::UnknownDelivery)
            );
        }
    }
    // Nor does its owner settle it from anywhere but the backend it runs
    // on. She is told so: it is hers.
    assert_eq!(
        world.run("prn-mina", settle.clone()),
        Err(Refusal::WrongHome)
    );
    let elsewhere = caller_at("prn-mina", "home-other");
    assert_eq!(
        world.host.run(&world.policy, &elsewhere, &settle),
        Err(Refusal::WrongHome)
    );
    assert_eq!(
        world.host.run(&world.policy, &at_home, &settle),
        Ok(Reply::Done)
    );
    // Settled once: a second answer changes nothing.
    let again = Command::Settle {
        delivery,
        settlement: Settlement::Refused,
    };
    assert_eq!(
        world.host.run(&world.policy, &at_home, &again),
        Ok(Reply::Done)
    );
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

#[test]
fn a_direct_conversation_reaches_only_the_agent_that_is_one_of_its_two_parties() {
    let Design {
        mut world,
        lead,
        reviewer,
        bot,
    } = design();
    let open = |world: &mut World, person: &str, id: &str, with: &PrincipalId| {
        world.open_dm(person, id, with, "design")
    };
    open(&mut world, "prn-mina", "dm-lead", &lead).expect("opened");
    open(&mut world, "prn-mina", "dm-theo", &principal("prn-theo")).expect("opened");
    // Records no command writes: a second agent holds a seat in each.
    let facts = world.host.policy_facts();
    facts.add_row(support::world::row_on(
        "r-stray-1",
        &reviewer,
        "agent.seat",
        "dm-lead",
    ));
    facts.add_row(support::world::row_on(
        "r-stray-2",
        &bot,
        "agent.seat",
        "dm-theo",
    ));

    // What Mina says to her lead reaches her lead and no other agent.
    let seq = world.post("prn-mina", "dm-lead", None, "what next?", &[]);
    assert_eq!(
        deliveries(&world),
        [("lead".to_string(), seq, DeliveryState::Pending)]
    );
    // What two people say to each other reaches no agent.
    world.post("prn-mina", "dm-theo", None, "lunch?", &[]);
    assert_eq!(deliveries(&world).len(), 1);
}

#[test]
fn a_request_relayed_through_someone_else_s_agent_is_not_its_owner_s() {
    let Design {
        mut world,
        lead,
        reviewer,
        bot,
    } = design();
    // Only Mina reaches her reviewer. Her lead is open to the channel, and
    // also sits in a channel Theo is not in.
    let owner_only = AgentSettings {
        mentions: Some(MentionPolicy::OwnerOnly),
        ..AgentSettings::default()
    };
    world.mina_home.set_settings(agent("reviewer"), owner_only);
    world.channel("prn-mina", "plans", Visibility::Private);
    world.seat("prn-mina", "plans", &lead).expect("seated");

    // Mina asks Theo's bot. The bot, working for her, passes it on to both
    // of her agents.
    let asked = world.post("prn-mina", "design", None, "bot, ask around", &[&bot]);
    assert_eq!(world.link("prn-theo").deliver(NOW).len(), 1);
    world.turn_starts("prn-theo", "bot", TurnCause::Unattributed);
    let relay = world.message("design", Some(asked), "Mina asks: ...", &[&reviewer, &lead]);
    let relayed = world.link("prn-theo").as_agent(&agent("bot"), &relay, NOW);
    let Ok(Reply::Posted { seq, .. }) = relayed else {
        panic!("the bot relays: {relayed:?}")
    };
    let sent: Vec<_> = world
        .host
        .deliveries()
        .filter(|delivery| delivery.seq == seq)
        .collect();
    assert_eq!(sent.len(), 2);
    for delivery in sent {
        // Still Mina's request, and one that passed through Theo's agent.
        assert_eq!(delivery.sender.requester, principal("prn-mina"));
        assert_eq!(delivery.sender.through, [principal("prn-theo")]);
    }

    // At Mina's backend it is nobody's own. The reviewer does not take it,
    // and the lead takes it as a teammate's.
    let inbox = world.link("prn-mina").deliver(NOW);
    let reached: Vec<_> = inbox
        .iter()
        .map(|item| (item.agent.as_str(), item.by_owner))
        .collect();
    assert_eq!(reached, [("lead", false)]);
    let refused = world
        .host
        .deliveries()
        .find(|delivery| delivery.principal == reviewer);
    assert_eq!(refused.expect("made").state, DeliveryState::Refused);
    world.turn_starts("prn-mina", "lead", TurnCause::Unattributed);
    assert_eq!(
        start_child(&world.mina_home, &agent("lead")),
        Err(HomeRefusal::StartNeedsOwner)
    );
    let shown = acting_for(&world.mina_home, &agent("lead")).expect("acting for someone");
    assert_eq!(
        (shown.requester, shown.through),
        (principal("prn-mina"), vec![principal("prn-theo")])
    );

    // The lead is bounded by Theo too: where Theo may not write, it writes
    // nothing for this request.
    let leak = world.message("plans", None, "as asked", &[]);
    assert_eq!(
        world.link("prn-mina").as_agent(&agent("lead"), &leak, NOW),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::Requester)))
    );
    // And passing it on to the reviewer does not make it Mina's own again.
    let onward = world.message("design", Some(asked), "reviewer, please", &[&reviewer]);
    world
        .link("prn-mina")
        .as_agent(&agent("lead"), &onward, NOW)
        .expect("posted in the open");
    assert!(world.link("prn-mina").deliver(NOW).is_empty());

    // What Mina herself asks the reviewer is taken, as hers.
    world.post("prn-mina", "design", None, "reviewer, a word", &[&reviewer]);
    let own = world.link("prn-mina").deliver(NOW);
    assert_eq!(
        own.iter().map(|item| item.by_owner).collect::<Vec<_>>(),
        [true]
    );
}

#[test]
fn a_backend_names_only_a_delivery_that_went_to_its_own_person_s_agents() {
    let Design {
        mut world,
        lead,
        reviewer,
        ..
    } = design();
    world.post("prn-mina", "design", None, "lead, a word", &[&lead]);
    let hers = world.host.deliveries().next().expect("one").id.clone();
    let post = world.message("design", None, "reviewer, Mina says...", &[&reviewer]);
    // Theo's backend says his bot's turn started with Mina's own request
    // to her lead.
    let forged = |for_delivery| dure_team::host::Caller {
        acting: Some(Acting {
            agent: world.theo_principal("bot"),
            for_delivery,
        }),
        ..caller_at("prn-theo", "home-theo")
    };

    // It is refused as a delivery that was never made is: which there are
    // is not his backend's to learn.
    let unknown = dure_team::id::DeliveryId::new("dlv-never").expect("valid");
    for named in [hers, unknown] {
        assert_eq!(
            world
                .host
                .clone()
                .run(&world.policy, &forged(Some(named)), &post),
            Err(Refusal::UnknownDelivery)
        );
    }
    // Naming none, the bot speaks for Theo and nobody else.
    assert_eq!(
        world.host.run(&world.policy, &forged(None), &post),
        Ok(Reply::Posted {
            seq: 2,
            not_delivered: Vec::new(),
        })
    );
    let sent = world
        .host
        .deliveries()
        .find(|delivery| delivery.seq == 2)
        .expect("made");
    assert_eq!(sent.sender.requester, principal("prn-theo"));
}

#[test]
fn a_turn_starts_only_with_a_delivery_its_backend_took() {
    let Design {
        mut world,
        reviewer,
        bot,
        ..
    } = design();
    // Mina names Theo's bot. The delivery is his backend's to take.
    world.post("prn-mina", "design", None, "bot, a word", &[&bot]);
    let asked = world.host.deliveries().next().expect("one").id.clone();
    let post = world.message("design", None, "reviewer, Mina says...", &[&reviewer]);
    let citing = || dure_team::host::Caller {
        acting: Some(Acting {
            agent: bot.clone(),
            for_delivery: Some(asked.clone()),
        }),
        ..caller_at("prn-theo", "home-theo")
    };
    let settle = |settlement| Command::Settle {
        delivery: asked.clone(),
        settlement,
    };
    let theo_s = caller_at("prn-theo", "home-theo");

    // Until his backend says it took it, no turn of the bot's started
    // with it: nothing is posted in Mina's name, or against her reach.
    let written = world.host.written();
    assert_eq!(
        world.host.run(&world.policy, &citing(), &post),
        Err(Refusal::DeliveryNotTaken)
    );
    // One it refused never reached the bot at all.
    let mut refused = world.host.clone();
    refused
        .run(&world.policy, &theo_s, &settle(Settlement::Refused))
        .expect("settled");
    let written_refused = refused.written();
    assert_eq!(
        refused.run(&world.policy, &citing(), &post),
        Err(Refusal::DeliveryNotTaken)
    );
    assert_eq!(refused.written(), written_refused);
    assert_eq!(world.host.written(), written);

    // Taken, it is what the bot's turn started with: the bot writes for
    // Mina, and what it sends on is her request.
    world
        .host
        .run(&world.policy, &theo_s, &settle(Settlement::Taken))
        .expect("settled");
    let posted = world.host.run(&world.policy, &citing(), &post);
    assert!(
        matches!(posted, Ok(Reply::Posted { seq: 2, .. })),
        "{posted:?}"
    );
    let sent = world
        .host
        .deliveries()
        .find(|delivery| delivery.seq == 2)
        .expect("made");
    assert_eq!(sent.sender.requester, principal("prn-mina"));
}

#[test]
fn nobody_registers_an_agent_onto_someone_else_s_backend() {
    let Design {
        mut world, lead, ..
    } = design();
    let register = Command::RegisterAgent {
        agent: agent("lead"),
        managers: Vec::new(),
    };
    // A command names no backend: without one the transport proved, there
    // is nothing to register.
    assert_eq!(
        world.run("prn-theo", register.clone()),
        Err(Refusal::NoHome)
    );

    // Theo registers an agent called "lead". It is his, on his backend.
    let registered = world.host.run(
        &world.policy,
        &caller_at("prn-theo", "home-theo"),
        &register,
    );
    let Ok(Reply::Agent { principal: his }) = registered else {
        panic!("registered: {registered:?}");
    };
    assert_ne!(his, lead);
    assert_eq!(
        world
            .host
            .agent_home(&his)
            .map(|(home, _)| home.to_string()),
        Some("home-theo".into())
    );
    world.seat("prn-theo", "design", &his).expect("seated");
    let seq = world.post("prn-theo", "design", None, "lead, do this", &[&his]);

    // Nothing of it travels to Mina's backend.
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    let made = world
        .host
        .deliveries()
        .find(|delivery| delivery.seq == seq)
        .expect("made")
        .clone();
    assert_eq!(
        (made.home.as_str(), made.state),
        ("home-theo", DeliveryState::Pending)
    );
    // Were it carried there all the same, Mina's backend would not take it
    // for her lead: the name is hers, the principal is not.
    let misrouted = dure_team::host::Deliver {
        organization: support::world::org(support::world::HARBOR),
        delivery: made,
    };
    assert_eq!(
        dure_team::home::receive(&world.mina_home, &misrouted),
        dure_team::home::Receipt::Refused(HomeRefusal::WrongAgent)
    );
}

#[test]
fn an_agent_reads_as_itself_for_whoever_it_is_working_for() {
    let Design {
        mut world, lead, ..
    } = design();
    world.channel("prn-mina", "plans", Visibility::Private);
    world.seat("prn-mina", "plans", &lead).expect("seated");
    world.post("prn-mina", "plans", None, "not for everyone", &[]);
    let timeline = |id: &str| Query::Timeline {
        conversation: conversation(id),
        range: dure_team::conversation::Range::Latest,
        limit: 10,
    };
    let readable = |world: &mut World| {
        let list = Query::Conversations {
            after: None,
            limit: 50,
        };
        match world
            .link("prn-mina")
            .ask_as_agent(&agent("lead"), &list, NOW)
        {
            Ok(Answer::Conversations { items, .. }) => items
                .iter()
                .map(|found| found.conversation.id.to_string())
                .collect::<Vec<_>>(),
            other => panic!("the lead's conversations: {other:?}"),
        }
    };
    // Under its owner alone, the lead reads where it is seated: not the
    // open channel it has no seat in, though Mina reads that one.
    assert_eq!(readable(&mut world), ["design", "plans"]);

    // Working for Theo, it reads only what Theo may read too.
    world.post(
        "prn-theo",
        "design",
        None,
        "lead, what is in plans?",
        &[&lead],
    );
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    world.turn_starts("prn-mina", "lead", TurnCause::Unattributed);
    assert_eq!(readable(&mut world), ["design"]);
    assert_eq!(
        world
            .link("prn-mina")
            .ask_as_agent(&agent("lead"), &timeline("plans"), NOW),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::Requester)))
    );
    assert!(
        world
            .link("prn-mina")
            .ask_as_agent(&agent("lead"), &timeline("design"), NOW)
            .is_ok()
    );
    let granted = Query::Granted {
        resource: support::resource("org-harbor/conversation/plans"),
    };
    match world
        .link("prn-mina")
        .ask_as_agent(&agent("lead"), &granted, NOW)
    {
        Ok(Answer::Granted(actions)) => {
            let names: Vec<_> = actions.iter().map(ToString::to_string).collect();
            assert!(
                !names.contains(&"conversation.read".to_string()),
                "{names:?}"
            );
            assert!(!names.contains(&"message.post".to_string()), "{names:?}");
        }
        other => panic!("what the lead may do in plans: {other:?}"),
    }

    // A query for an agent is never answered as the person who sent it.
    let not_hers = dure_team::host::Caller {
        acting: Some(Acting {
            agent: lead,
            for_delivery: None,
        }),
        ..caller_at("prn-theo", "home-theo")
    };
    assert_eq!(
        world
            .host
            .ask(&world.policy, &not_hers, &timeline("design")),
        Err(Refusal::Denied(DenyReason::Reserved))
    );
}

#[test]
fn a_message_deleted_before_it_was_delivered_is_not_delivered() {
    let Design {
        mut world, lead, ..
    } = design();
    // Theo writes to the lead while its backend is away, thinks better of
    // one message and changes another.
    let gone = world.post("prn-theo", "design", None, "lead, the key is…", &[&lead]);
    let changed = world.post("prn-theo", "design", None, "lead, look at ths", &[&lead]);
    let delete = Command::Delete {
        conversation: conversation("design"),
        seq: gone,
        signed: None,
    };
    world.run("prn-theo", delete).expect("deleted");
    let edit = Command::Edit {
        conversation: conversation("design"),
        seq: changed,
        body: "lead, look at this".to_string(),
        signed: None,
    };
    world.run("prn-theo", edit).expect("changed");
    // What was deleted is no longer anyone's to read, the agent included:
    // its delivery is closed and nothing of it is sent. What was changed
    // goes once, with the latest words.
    let inbox = world.link("prn-mina").deliver(NOW);
    let texts: Vec<&str> = inbox.iter().map(|item| item.body.as_str()).collect();
    assert_eq!(texts, ["lead, look at this"]);
    let states: Vec<(u64, DeliveryState)> = world
        .host
        .deliveries()
        .map(|delivery| (delivery.seq, delivery.state))
        .collect();
    assert_eq!(
        states,
        [
            (gone, DeliveryState::Cancelled),
            (changed, DeliveryState::Cancelled),
            (changed, DeliveryState::Taken)
        ]
    );
    // The host keeps no copy of the deleted text either, nor of the text it
    // sent on: once settled, a delivery is sent no more.
    let kept: Vec<(u64, &str)> = world
        .host
        .deliveries()
        .map(|delivery| (delivery.seq, delivery.body.as_str()))
        .collect();
    assert_eq!(kept, [(gone, ""), (changed, ""), (changed, "")]);
}

/// Taking an agent out takes everything it has there, also a seat that ran
/// out and what stands beside it.
#[test]
fn an_agent_whose_seat_ran_out_is_taken_out_whole() {
    let Design { mut world, bot, .. } = design();
    world.host.policy_facts().add_row(support::world::row_on(
        "r-up",
        &bot,
        "agent.uploader",
        "design",
    ));
    let place = world.host.rows().iter().find(|row| {
        row.role.as_str() == "agent.seat"
            && row.object.id == conversation("design")
            && matches!(&row.subject, dure_team::policy::Subject::Principal { id } if id == &bot)
    });
    let mut seat = place.expect("a seat").clone();
    seat.condition.expires_at_ms = Some(NOW);
    world.host.policy_facts().remove_row(&seat.id);
    world.host.policy_facts().add_row(seat);
    let design = support::world::conversation("design");
    let left = |world: &World| {
        let on = |row: &&dure_team::policy::RelationRow| row.object.id == design;
        let of = |row: &&dure_team::policy::RelationRow| matches!(&row.subject, dure_team::policy::Subject::Principal { id } if id == &bot);
        world.host.rows().iter().filter(on).filter(of).count()
    };
    assert_eq!(left(&world), 2);
    let unseat = Command::UnseatAgent {
        conversation: design.clone(),
        agent: bot.clone(),
    };
    for written in [2, 0] {
        assert_eq!(left(&world), written);
        assert_eq!(world.run("prn-theo", unseat.clone()), Ok(Reply::Done));
    }
    assert_eq!(left(&world), 0);
}

/// The backend took a delivery, and its word that it did was lost. Then the
/// message was deleted, so the host withdrew the delivery instead of sending
/// it again. The agent has it all the same, and goes on with its turn once
/// its backend says so.
#[test]
fn a_delivery_that_was_taken_is_taken_though_its_message_is_gone_since() {
    let Design { mut world, bot, .. } = design();
    let asked = world.post("prn-mina", "design", None, "bot, a word", &[&bot]);
    let delivery = world.host.deliveries().next().expect("one").id.clone();
    let delete = Command::Delete {
        conversation: conversation("design"),
        seq: asked,
        signed: None,
    };
    world.run("prn-mina", delete).expect("deleted");
    assert!(world.link("prn-theo").deliver(NOW).is_empty());
    let state = |host: &dure_team::memory::MemoryHost| host.deliveries().next().expect("one").state;
    assert_eq!(state(&world.host), DeliveryState::Cancelled);

    let theo_s = caller_at("prn-theo", "home-theo");
    let citing = dure_team::host::Caller {
        acting: Some(Acting {
            agent: bot.clone(),
            for_delivery: Some(delivery.clone()),
        }),
        ..theo_s.clone()
    };
    let answer = world.message("design", None, "done", &[]);
    for (settlement, then, posts) in [
        // What was withdrawn is not refused as well.
        (Settlement::Refused, DeliveryState::Cancelled, false),
        (Settlement::Taken, DeliveryState::Taken, true),
        // And taken once, it stays taken.
        (Settlement::Refused, DeliveryState::Taken, true),
    ] {
        let settle = Command::Settle {
            delivery: delivery.clone(),
            settlement,
        };
        world
            .host
            .run(&world.policy, &theo_s, &settle)
            .expect("heard");
        assert_eq!(state(&world.host), then, "{settlement:?}");
        let posted = world.host.run(&world.policy, &citing, &answer);
        assert_eq!(posted.is_ok(), posts, "{settlement:?}");
    }
}

#[test]
fn an_agent_changes_a_message_only_for_whom_it_wrote_it() {
    let Design {
        mut world, lead, ..
    } = design();
    let as_lead = |world: &mut World, command: Command| {
        world
            .link("prn-mina")
            .as_agent(&agent("lead"), &command, NOW)
    };
    let edit = |seq| Command::Edit {
        conversation: conversation("design"),
        seq,
        body: "changed".to_string(),
        signed: None,
    };
    let delete = |seq| Command::Delete {
        conversation: conversation("design"),
        seq,
        signed: None,
    };
    let made_for_another = Err(LinkRefusal::Host(Refusal::Denied(
        DenyReason::MadeForAnother,
    )));

    // Under its owner, the lead posts a status.
    let status = world.message("design", None, "status: green", &[]);
    let Ok(Reply::Posted { seq: own, .. }) = as_lead(&mut world, status) else {
        panic!("posted")
    };
    // Theo asks it something, and it answers him.
    let asked = world.post(
        "prn-theo",
        "design",
        None,
        "lead, change your status",
        &[&lead],
    );
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    world.turn_starts("prn-mina", "lead", TurnCause::Unattributed);
    let answer = world.message("design", Some(asked), "it is green", &[]);
    let Ok(Reply::Posted { seq: for_theo, .. }) = as_lead(&mut world, answer) else {
        panic!("posted")
    };

    // For Theo it changes what it wrote for Theo, and nothing it wrote
    // under its owner.
    assert_eq!(as_lead(&mut world, edit(own)), made_for_another);
    assert_eq!(as_lead(&mut world, delete(own)), made_for_another);
    assert_eq!(as_lead(&mut world, edit(for_theo)), Ok(Reply::Done));

    // Back under its owner, it is the other way round.
    world.turn_ends("prn-mina", "lead");
    world.turn_starts("prn-mina", "lead", TurnCause::Owner);
    assert_eq!(as_lead(&mut world, delete(for_theo)), made_for_another);
    assert_eq!(as_lead(&mut world, edit(own)), Ok(Reply::Done));

    // Its owner's own mention is its owner's authority too: what it wrote
    // under her alone, it still changes when she asks it in the channel.
    world.turn_ends("prn-mina", "lead");
    world.post("prn-mina", "design", None, "lead, fix the status", &[&lead]);
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    world.turn_starts("prn-mina", "lead", TurnCause::Unattributed);
    assert_eq!(as_lead(&mut world, edit(own)), Ok(Reply::Done));
    assert_eq!(as_lead(&mut world, delete(for_theo)), made_for_another);
}

#[test]
fn an_agent_s_mention_is_withdrawn_when_the_person_it_worked_for_loses_their_place() {
    let Design {
        mut world,
        lead,
        reviewer,
        ..
    } = design();
    let asked = world.post(
        "prn-theo",
        "design",
        None,
        "lead, ask the reviewer",
        &[&lead],
    );
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    world.turn_starts("prn-mina", "lead", TurnCause::Unattributed);
    let relay = world.message(
        "design",
        Some(asked),
        "reviewer, Theo asks...",
        &[&reviewer],
    );
    let relayed = world.link("prn-mina").as_agent(&agent("lead"), &relay, NOW);
    let Ok(Reply::Posted { seq, .. }) = relayed else {
        panic!("the lead relays: {relayed:?}")
    };

    // Theo leaves the channel before the lead's mention goes out. The lead
    // is still seated and could mention the reviewer for itself: for Theo
    // it no longer does.
    let row = world
        .host
        .rows()
        .iter()
        .find(|row| row.id.as_str() == "r-design-theo");
    let row = row.expect("Theo's member row").id.clone();
    world.host.policy_facts().remove_row(&row);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    let withdrawn = world
        .host
        .deliveries()
        .find(|delivery| delivery.seq == seq)
        .expect("made");
    assert_eq!(withdrawn.state, DeliveryState::Cancelled);
}

#[test]
fn an_agent_does_not_say_what_only_its_backend_says() {
    let Design {
        mut world,
        lead,
        reviewer,
        ..
    } = design();
    world.post("prn-theo", "design", None, "lead?", &[&lead]);
    let delivery = world.host.deliveries().next().expect("one").id.clone();
    // Through its backend's link, the lead tries to free itself of a
    // manager, to settle its own delivery, and to bring in another agent.
    for command in [
        Command::SetManagers {
            agent: lead.clone(),
            managers: vec![reviewer],
        },
        Command::Settle {
            delivery,
            settlement: Settlement::Refused,
        },
        Command::RegisterAgent {
            agent: agent("helper"),
            managers: Vec::new(),
        },
    ] {
        assert_eq!(
            world
                .link("prn-mina")
                .as_agent(&agent("lead"), &command, NOW),
            Err(LinkRefusal::Host(Refusal::BackendOnly)),
            "{command:?}"
        );
    }
    assert_eq!(world.host.managers(&lead), vec![]);
    assert_eq!(
        world.host.deliveries().next().expect("one").state,
        DeliveryState::Pending
    );
}

#[test]
fn whoever_may_write_but_not_call_on_agents_reaches_no_agent() {
    let Design {
        mut world, lead, ..
    } = design();
    // The vocabulary is data. Here a guest of a conversation may write and
    // name people, and may not call on agents.
    let guest = dure_team::policy::RoleDef {
        name: "conversation.guest",
        on: "conversation",
        actions: &[
            "conversation.read",
            "message.post",
            "thread.reply",
            "mention.person",
        ],
        holders: &["person"],
        requires: None,
    };
    world.policy = dure_team::policy::Policy::v1()
        .with_role(guest)
        .expect("a valid role");
    let vera = principal("prn-vera");
    let invited = support::world::row_on("r-design-vera", &vera, "conversation.guest", "design");
    world.host.policy_facts().add_row(invited);
    let status = world.message("design", None, "status: green", &[]);
    let started = world
        .link("prn-mina")
        .as_agent(&agent("lead"), &status, NOW);
    let Ok(Reply::Posted { seq: root, .. }) = started else {
        panic!("the lead posts: {started:?}")
    };

    // She names a person, and may.
    world.post(
        "prn-vera",
        "design",
        None,
        "theo, see this",
        &[&principal("prn-theo")],
    );
    // She names an agent, and may not.
    let named = world.message("design", None, "lead?", &[&lead]);
    assert_eq!(
        world.run("prn-vera", named),
        Err(Refusal::Denied(DenyReason::NoGrant))
    );
    // Her reply in the lead's thread is posted, and reaches no agent
    // unnamed either.
    world.post("prn-vera", "design", Some(root), "looks fine", &[]);
    assert!(deliveries(&world).is_empty());
}

/// The state of the one delivery of message `seq`.
fn state_of(world: &World, seq: u64) -> DeliveryState {
    let mut made = world
        .host
        .deliveries()
        .filter(|delivery| delivery.seq == seq);
    let state = made.next().expect("a delivery").state;
    assert!(made.next().is_none(), "one delivery of that message");
    state
}

#[test]
fn a_delivery_that_waits_for_a_turn_to_end_is_held_then_taken() {
    let Design {
        mut world, lead, ..
    } = design();
    // The lead is in a turn of Mina's own. What Theo sends it waits.
    world.turn_starts("prn-mina", "lead", TurnCause::Owner);
    let seq = world.post("prn-theo", "design", None, "lead, a question", &[&lead]);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    assert_eq!(state_of(&world, seq), DeliveryState::Held);
    // It is at the backend now: the host does not send it again, and it no
    // longer counts as waiting to be sent.
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    assert_eq!(world.host.queued(&lead, 10), 0);
    // Had the word that it is held never reached the host, the host would
    // send it again. The backend has seen it, and says what is so now:
    // that it still waits, not that it was taken.
    let delivery = world
        .host
        .deliveries()
        .find(|delivery| delivery.seq == seq)
        .expect("made")
        .clone();
    world.host.apply(vec![Change::SettleDelivery {
        id: delivery.id.clone(),
        state: DeliveryState::Pending,
    }]);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    assert_eq!(state_of(&world, seq), DeliveryState::Held);

    // The turn ends, the agent gets it, and the host is told.
    let moved = world.turn_ends("prn-mina", "lead");
    assert_eq!(moved.inbox.len(), 1);
    assert_eq!(state_of(&world, seq), DeliveryState::Taken);
    // Telling it again, or anything else after the end, changes nothing.
    let delivery = world
        .host
        .deliveries()
        .find(|delivery| delivery.seq == seq)
        .expect("made")
        .id
        .clone();
    let written = world.host.written();
    for settlement in [
        Settlement::Taken,
        Settlement::Held,
        Settlement::Dropped,
        Settlement::Refused,
    ] {
        let settle = Command::Settle {
            delivery: delivery.clone(),
            settlement,
        };
        let from_mina = caller_at("prn-mina", "home-mina");
        assert_eq!(
            world.host.run(&world.policy, &from_mina, &settle),
            Ok(Reply::Done)
        );
    }
    assert_eq!(world.host.written(), written);
    assert_eq!(state_of(&world, seq), DeliveryState::Taken);
}

/// A message deleted while its delivery waits for the agent's turn to end
/// is cancelled by the host. The home lets it go unread.
#[test]
fn a_delivery_whose_message_is_deleted_while_it_waits_is_cancelled() {
    let Design {
        mut world, lead, ..
    } = design();
    world.turn_starts("prn-mina", "lead", TurnCause::Owner);
    let seq = world.post("prn-theo", "design", None, "lead, a question", &[&lead]);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    assert_eq!(state_of(&world, seq), DeliveryState::Held);
    let delete = Command::Delete {
        conversation: conversation("design"),
        seq,
        signed: None,
    };
    world.run("prn-theo", delete).expect("deleted");
    // The home learns it: a home on the host's own backend from the host's
    // record.
    let id = world
        .host
        .deliveries()
        .find(|delivery| delivery.seq == seq)
        .expect("made")
        .id
        .clone();
    world.mina_home.withdraw(id);

    let moved = world.turn_ends("prn-mina", "lead");
    assert!(moved.inbox.is_empty(), "{moved:?}");
    assert_eq!(state_of(&world, seq), DeliveryState::Cancelled);
}

#[test]
fn a_delivery_that_waited_and_was_let_go_is_reported_as_dropped() {
    let Design {
        mut world, lead, ..
    } = design();
    // Held while the lead works for Mina, and the lead's process exits:
    // nothing that waited will be read.
    world.turn_starts("prn-mina", "lead", TurnCause::Owner);
    let first = world.post("prn-theo", "design", None, "lead?", &[&lead]);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    assert_eq!(state_of(&world, first), DeliveryState::Held);
    let moved = world.observe("prn-mina", "lead", &Observed::Exited);
    assert_eq!(moved.dropped.len(), 1);
    assert_eq!(state_of(&world, first), DeliveryState::Dropped);

    // Held again, and Mina closes her lead to everyone but herself before
    // the turn ends: it is dropped then, and the host is told the same.
    world.turn_starts("prn-mina", "lead", TurnCause::Owner);
    let second = world.post("prn-theo", "design", None, "lead??", &[&lead]);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    let owner_only = AgentSettings {
        mentions: Some(MentionPolicy::OwnerOnly),
        ..AgentSettings::default()
    };
    world.mina_home.set_settings(agent("lead"), owner_only);
    let moved = world.turn_ends("prn-mina", "lead");
    assert!(moved.inbox.is_empty());
    assert_eq!(state_of(&world, second), DeliveryState::Dropped);
    // What was dropped stays dropped.
    assert_eq!(state_of(&world, first), DeliveryState::Dropped);
}

/// The host never heard that a delivery was held, and the agent was gone
/// before it sends it again. It is told that nobody read it.
#[test]
fn a_delivery_that_was_let_go_is_not_taken_when_it_is_sent_again() {
    let Design {
        mut world, lead, ..
    } = design();
    world.turn_starts("prn-mina", "lead", TurnCause::Owner);
    let seq = world.post("prn-theo", "design", None, "lead?", &[&lead]);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    let made = world.host.deliveries().next().expect("one").id.clone();
    world.observe("prn-mina", "lead", &Observed::Exited);
    world.host.apply(vec![Change::SettleDelivery {
        id: made,
        state: DeliveryState::Pending,
    }]);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    assert_eq!(state_of(&world, seq), DeliveryState::Dropped);
}

/// A removed agent reads nothing again: what waited for it is dropped, and
/// what was unread in its inbox no longer claims a turn of it.
#[test]
fn a_removed_agent_lets_go_of_what_claimed_its_turn() {
    let Design {
        mut world, lead, ..
    } = design();
    let zoe = support::world::member_row("r-design-zoe", "prn-zoe", "design");
    world.host.policy_facts().add_row(zoe);
    world.post("prn-theo", "design", None, "lead, a question", &[&lead]);
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    let behind = world.post("prn-zoe", "design", None, "lead, another", &[&lead]);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    assert_eq!(state_of(&world, behind), DeliveryState::Held);

    let moved = world.observe("prn-mina", "lead", &Observed::Removed);
    assert_eq!(moved.dropped.len(), 1);
    assert_eq!(state_of(&world, behind), DeliveryState::Dropped);
    let turn = HomeFacts::turn(&world.mina_home, &agent("lead"));
    assert!(matches!(turn, Turn::Idle { .. }), "{turn:?}");
}

/// What came behind an unread request, while the agent was gone, is next
/// once the owner clears that request.
#[test]
fn clearing_an_agents_origin_gives_it_what_waited_behind() {
    let Design {
        mut world, lead, ..
    } = design();
    let zoe = support::world::member_row("r-design-zoe", "prn-zoe", "design");
    world.host.policy_facts().add_row(zoe);
    world.post("prn-theo", "design", None, "lead, a question", &[&lead]);
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    world.observe("prn-mina", "lead", &Observed::Exited);
    let behind = world.post("prn-zoe", "design", None, "lead, another", &[&lead]);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    assert_eq!(state_of(&world, behind), DeliveryState::Held);

    let moved = dure_team::home::clear_origin(&world.mina_home, &agent("lead")).expect("cleared");
    assert_eq!(moved.inbox.len(), 1);
    world.mina_home.apply(moved.changes.clone());
    world.link("prn-mina").report(&moved, NOW);
    assert_eq!(state_of(&world, behind), DeliveryState::Taken);
    // It is hers now, and there is nothing behind it.
    let asks = dure_team::home::acting_for(&world.mina_home, &agent("lead"));
    assert_eq!(
        asks.map(|origin| origin.requester),
        Some(principal("prn-zoe"))
    );
    let moved = dure_team::home::clear_origin(&world.mina_home, &agent("lead")).expect("cleared");
    assert!(moved.inbox.is_empty() && moved.settled.is_empty());
    world.mina_home.apply(moved.changes);
    assert_eq!(
        dure_team::home::acting_for(&world.mina_home, &agent("lead")),
        None
    );
}

#[test]
fn a_backend_that_never_said_it_held_a_delivery_still_says_what_became_of_it() {
    let Design {
        mut world, lead, ..
    } = design();
    let seq = world.post("prn-theo", "design", None, "lead?", &[&lead]);
    let delivery = world
        .host
        .deliveries()
        .find(|delivery| delivery.seq == seq)
        .expect("made")
        .id
        .clone();
    let from_mina = caller_at("prn-mina", "home-mina");
    let settle = |settlement| Command::Settle {
        delivery: delivery.clone(),
        settlement,
    };
    // What a newer backend says became of it, in a word this build does
    // not know, settles nothing and is refused as that.
    let written = world.host.written();
    assert_eq!(
        world
            .host
            .run(&world.policy, &from_mina, &settle(Settlement::Unknown)),
        Err(Refusal::Unsupported)
    );
    assert_eq!(world.host.written(), written);
    assert_eq!(state_of(&world, seq), DeliveryState::Pending);

    // While it is held the agent has not read it: no turn of the lead's
    // started with it, and nothing is done in Theo's name.
    let mut held = world.host.clone();
    held.run(&world.policy, &from_mina, &settle(Settlement::Held))
        .expect("settled");
    let citing = dure_team::host::Caller {
        acting: Some(Acting {
            agent: lead.clone(),
            for_delivery: Some(delivery.clone()),
        }),
        ..caller_at("prn-mina", "home-mina")
    };
    let answer = world.message("design", None, "for Theo", &[]);
    assert_eq!(
        held.run(&world.policy, &citing, &answer),
        Err(Refusal::DeliveryNotTaken)
    );

    // The word that it was held never arrived. That it was dropped does.
    assert_eq!(
        world
            .host
            .run(&world.policy, &from_mina, &settle(Settlement::Dropped)),
        Ok(Reply::Done)
    );
    assert_eq!(state_of(&world, seq), DeliveryState::Dropped);
    assert_eq!(
        world.host.run(&world.policy, &citing, &answer),
        Err(Refusal::DeliveryNotTaken)
    );
}

fn change_words(seq: u64, body: &str) -> Command {
    Command::Edit {
        conversation: conversation("design"),
        seq,
        body: body.into(),
        signed: None,
    }
}

#[test]
fn a_signed_channel_edit_and_retraction_reach_only_the_original_recipient_once() {
    let Design {
        mut world, lead, ..
    } = design();
    world.mina_home.join_remote(
        support::world::org(support::world::HARBOR),
        principal("prn-mina"),
    );
    let seq = world.post("prn-theo", "design", None, "old words", &[&lead]);
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    let edit = change_words(seq, "forged");
    assert!(world.run("prn-mina", edit.clone()).is_err());
    assert!(
        world
            .host
            .run(&world.policy, &caller("prn-theo"), &edit)
            .is_err()
    );
    world
        .run("prn-theo", change_words(seq, " old  \r\nwords "))
        .unwrap();
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    for words in ["intermediate", "latest"] {
        world.run("prn-theo", change_words(seq, words)).unwrap();
    }
    let inbox = world.link("prn-mina").deliver(NOW);
    assert_eq!(inbox.len(), 1);
    assert_eq!(inbox[0].thread, seq);
    assert!(inbox[0].body.contains(&format!("message {seq}")));
    assert!(
        inbox[0]
            .body
            .contains("go by these; if what you already did differs, say so")
    );
    assert!(inbox[0].body.contains("latest"));
    assert!(!inbox[0].body.contains("intermediate"));
    world
        .run(
            "prn-theo",
            Command::Delete {
                conversation: conversation("design"),
                seq,
                signed: None,
            },
        )
        .unwrap();
    let inbox = world.link("prn-mina").deliver(NOW);
    assert_eq!(inbox.len(), 1);
    assert!(inbox[0].body.contains(&format!("took message {seq} back")));
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
}

#[test]
fn the_home_releases_only_the_latest_words_after_a_hold() {
    let Design {
        mut world, lead, ..
    } = design();
    world.mina_home.join_remote(
        support::world::org(support::world::HARBOR),
        principal("prn-mina"),
    );
    world.turn_starts("prn-mina", "lead", TurnCause::Owner);
    let seq = world.post("prn-theo", "design", None, "old words", &[&lead]);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    let deleted = world.post("prn-theo", "design", None, "never release", &[&lead]);
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    world
        .run(
            "prn-theo",
            Command::Delete {
                conversation: conversation("design"),
                seq: deleted,
                signed: None,
            },
        )
        .unwrap();
    world
        .run("prn-theo", change_words(seq, "new words"))
        .unwrap();
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    let moved = world.turn_ends("prn-mina", "lead");
    let [dure_team::home::Released::Team(item)] = moved.inbox.as_slice() else {
        panic!("{moved:?}")
    };
    assert_eq!(item.body, "new words");
}

#[test]
fn agent_changes_and_moderation_never_speak_as_a_person() {
    let Design {
        mut world, lead, ..
    } = design();
    let post = world.message("design", None, "from the bot", &[&lead]);
    let Ok(Reply::Posted { seq, .. }) = world.as_agent("prn-theo", "bot", NOW, post) else {
        panic!("post")
    };
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    world
        .as_agent("prn-theo", "bot", NOW, change_words(seq, "different"))
        .unwrap();
    world
        .as_agent(
            "prn-theo",
            "bot",
            NOW,
            Command::Delete {
                conversation: conversation("design"),
                seq,
                signed: None,
            },
        )
        .unwrap();
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
    let Design {
        mut world, lead, ..
    } = design();
    let seq = world.post("prn-theo", "design", None, "from Theo", &[&lead]);
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    let remove = support::world::take_down(&world.host, &conversation("design"), seq);
    world.run("prn-mina", remove).unwrap();
    assert!(world.link("prn-mina").deliver(NOW).is_empty());
}

#[test]
fn host_and_home_reject_updates_that_cannot_be_a_persons_words() {
    let Design {
        mut world, lead, ..
    } = design();
    world.post("prn-theo", "design", None, "original", &[&lead]);
    let original = world
        .host
        .outgoing(&world.policy, world.mina_home.id(), NOW)
        .pop()
        .unwrap();
    for retracted in [false, true] {
        let mut bad = original.clone();
        if !retracted {
            bad.delivery.sender.kind = dure_team::id::PrincipalKind::new("agent").unwrap();
        }
        bad.delivery.update = Some(dure_team::conversation::DeliveryUpdate {
            previous: Some(bad.delivery.id.clone()),
            retracted,
            ..Default::default()
        });
        assert!(matches!(
            dure_team::home::receive(&world.mina_home, &bad),
            dure_team::home::Receipt::Refused(_)
        ));
        assert!(!bad.delivery.words("forged").contains("The person"));
        world.host.apply(vec![Change::ReviseDelivery(bad.delivery)]);
        assert!(
            world
                .host
                .outgoing(&world.policy, world.mina_home.id(), NOW)
                .is_empty()
        );
    }
}

#[test]
fn a_late_remote_take_cannot_settle_the_replacement_or_lose_a_retraction() {
    for deleted in [false, true] {
        let Design {
            mut world, lead, ..
        } = design();
        let seq = world.post("prn-theo", "design", None, "original", &[&lead]);
        let old = world.host.deliveries().next().unwrap().id.clone();
        world.run("prn-theo", change_words(seq, "newest")).unwrap();
        if deleted {
            world
                .run(
                    "prn-theo",
                    Command::Delete {
                        conversation: conversation("design"),
                        seq,
                        signed: None,
                    },
                )
                .unwrap();
        }
        for _ in 0..2 {
            world
                .host
                .run(
                    &world.policy,
                    &caller_at("prn-mina", "home-mina"),
                    &Command::Settle {
                        delivery: old.clone(),
                        settlement: Settlement::Taken,
                    },
                )
                .unwrap();
        }
        let inbox = world.link("prn-mina").deliver(NOW);
        assert_eq!(inbox.len(), 1);
        assert!(inbox[0].body.contains(if deleted {
            "took message"
        } else {
            "changed message"
        }));
        assert_eq!(inbox[0].body.contains("newest"), !deleted);
        assert!(world.link("prn-mina").deliver(NOW).is_empty());
    }
}
