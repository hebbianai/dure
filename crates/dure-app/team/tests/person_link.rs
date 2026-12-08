//! A person's command through their own backend's link: who it runs as,
//! and what the backend says in the person's place.

mod support;

use dure_team::conversation::Visibility;
use dure_team::home::{HomeAgent, HomeRefusal};
use dure_team::host::{Change, Command, HostFacts, Refusal, Reply, Settlement};
use dure_team::id::{DeliveryId, PrincipalId};
use dure_team::memory::LinkRefusal;
use dure_team::policy::{Attested, DenyReason};
use support::world::{HARBOR, NOW, World, agent, conversation, org, principal};

/// Makes an agent known to Mina's backend, managed by `manager`.
fn at_home(world: &mut World, name: &str, manager: Option<&str>) {
    world.mina_home.set_agent(
        agent(name),
        HomeAgent {
            organization: org(HARBOR),
            manager: manager.map(agent),
            skips_prompts: false,
        },
    );
}

/// Registers one of Mina's agents as her client would ask: through her
/// backend, confirmed on her device, naming `claimed` as its managers.
fn register(world: &mut World, name: &str, claimed: Vec<PrincipalId>) -> PrincipalId {
    let command = Command::RegisterAgent {
        agent: agent(name),
        managers: claimed,
    };
    let registered = world
        .link("prn-mina")
        .as_person(&command, NOW, Attested::Present);
    let Ok(Reply::Agent { principal }) = registered else {
        panic!("{name} is registered: {registered:?}");
    };
    world
        .mina_home
        .set_principal(agent(name), principal.clone());
    principal
}

fn seat(id: &str, agent: &PrincipalId) -> Command {
    Command::SeatAgent {
        conversation: conversation(id),
        agent: agent.clone(),
        with_managers: false,
    }
}

#[test]
fn a_person_s_command_through_their_backend_runs_as_that_person() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    let join = Command::Join {
        conversation: conversation("general"),
    };
    // Joining is something a person does on a device that holds the
    // organization's key. A backend proves its person and itself, and no
    // more: whether it was confirmed is the device's to say.
    assert_eq!(
        world.link("prn-theo").as_person(&join, NOW, Attested::No),
        Err(LinkRefusal::Host(Refusal::Denied(
            DenyReason::NeedsAttestation
        )))
    );
    assert_eq!(
        world
            .link("prn-theo")
            .as_person(&join, NOW, Attested::Present),
        Ok(Reply::Done)
    );
    // Writing needs no such confirmation, and what is written is Theo's
    // own, as written.
    let secret = "my key is sk-aaaaaaaaaaaaaaaaaaaaaaaa";
    let post = world.message("general", None, secret, &[]);
    let posted = world.link("prn-theo").as_person(&post, NOW, Attested::No);
    assert!(
        matches!(posted, Ok(Reply::Posted { seq: 1, .. })),
        "{posted:?}"
    );
    let message = world
        .host
        .message(&conversation("general"), 1)
        .expect("the message");
    assert_eq!(message.author, principal("prn-theo"));
    assert_eq!(message.body, secret);
    // The record of it names the backend it came through.
    let entry = world.host.audit().pop().expect("recorded");
    assert_eq!(
        (
            entry.record.principal.as_str(),
            entry.record.home.as_ref().map(|home| home.as_str())
        ),
        ("prn-theo", Some("home-theo"))
    );
}

#[test]
fn who_manages_an_agent_is_the_backend_s_to_say_not_the_request_s() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    at_home(&mut world, "lead", None);
    at_home(&mut world, "reviewer", Some("lead"));
    let lead = register(&mut world, "lead", Vec::new());
    // Mina's client says nobody manages the reviewer. Her backend knows
    // the lead does, and that is what the host is told.
    let reviewer = register(&mut world, "reviewer", Vec::new());
    assert_eq!(world.host.managers(&reviewer), std::slice::from_ref(&lead));
    // Nor does a chain her client makes up count: here, that the reviewer
    // manages the lead.
    at_home(&mut world, "checker", Some("reviewer"));
    let checker = register(&mut world, "checker", vec![lead.clone()]);
    assert_eq!(
        world.host.managers(&checker),
        [reviewer.clone(), lead.clone()]
    );

    // Seating the reviewer asks that the lead be seated: the chain the
    // host holds is the backend's.
    assert_eq!(
        world
            .link("prn-mina")
            .as_person(&seat("general", &reviewer), NOW, Attested::Present),
        Err(LinkRefusal::Host(Refusal::ManagerNotSeated))
    );
    // Mina takes the reviewer out from under the lead, at home. The next
    // time she seats it, the host is told first, and seats it alone.
    at_home(&mut world, "reviewer", None);
    assert_eq!(
        world
            .link("prn-mina")
            .as_person(&seat("general", &reviewer), NOW, Attested::Present),
        Ok(Reply::Done)
    );
    assert!(world.host.managers(&reviewer).is_empty());

    // Writing to an agent directly seats it beside whoever manages it, so
    // the host is told who that is now before that too. The checker is
    // under the reviewer at the host, and under nobody at home any more:
    // its conversation is opened with it alone.
    at_home(&mut world, "checker", None);
    let open = Command::OpenDm {
        with: checker.clone(),
        via: conversation("general"),
    };
    world
        .link("prn-mina")
        .as_person(&seat("general", &checker), NOW, Attested::Present)
        .expect("seated");
    at_home(&mut world, "checker", Some("reviewer"));
    let opened = world
        .link("prn-mina")
        .as_person(&open, NOW, Attested::Present);
    assert!(
        matches!(opened, Ok(Reply::Conversation { .. })),
        "{opened:?}"
    );
    assert_eq!(
        world.host.managers(&checker),
        std::slice::from_ref(&reviewer)
    );
}

#[test]
fn what_only_a_backend_says_is_not_sent_for_a_person() {
    let mut world = World::harbor();
    at_home(&mut world, "lead", None);
    let lead = register(&mut world, "lead", Vec::new());
    let written = world.host.written();
    let chain = Command::SetManagers {
        agent: lead,
        managers: Vec::new(),
    };
    let settle = Command::Settle {
        delivery: DeliveryId::new("dlv-1").expect("valid"),
        settlement: Settlement::Taken,
    };
    for command in [chain, settle] {
        assert_eq!(
            world
                .link("prn-mina")
                .as_person(&command, NOW, Attested::Present),
            Err(LinkRefusal::Home(HomeRefusal::BackendOnly)),
            "{command:?}"
        );
    }
    assert_eq!(world.host.written(), written);
    // An agent this backend does not know is not registered through it.
    let unknown = Command::RegisterAgent {
        agent: agent("nobody"),
        managers: Vec::new(),
    };
    assert_eq!(
        world
            .link("prn-mina")
            .as_person(&unknown, NOW, Attested::Present),
        Err(LinkRefusal::Home(HomeRefusal::UnknownAgent))
    );
}

#[test]
fn someone_else_s_agent_is_asked_of_the_host_as_it_is() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.join("prn-theo", "general");
    let bot = world.register("prn-theo", "bot", None);
    let helper = world.register("prn-theo", "helper", Some("bot"));
    // Mina's backend knows nothing of Theo's agents: it says nothing of
    // who manages them, and the host answers her as it would anyone.
    let written = world.host.written();
    assert_eq!(
        world
            .link("prn-mina")
            .as_person(&seat("general", &helper), NOW, Attested::Present),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::Reserved)))
    );
    assert_eq!(world.host.written(), written);
    assert_eq!(world.host.managers(&helper), std::slice::from_ref(&bot));

    // A chain no command would write: Theo's helper under Mina's lead.
    // Seating the helper with its managers seats nobody of hers.
    let lead = world.register("prn-mina", "lead", None);
    world.host.apply(vec![Change::SetManagers {
        agent: helper.clone(),
        managers: vec![lead],
    }]);
    let with_managers = Command::SeatAgent {
        conversation: conversation("general"),
        agent: helper,
        with_managers: true,
    };
    assert_eq!(
        world.run("prn-theo", with_managers),
        Err(Refusal::Denied(DenyReason::Reserved))
    );
}
