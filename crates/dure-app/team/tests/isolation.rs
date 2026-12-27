//! Nothing crosses an organization, and an agent writes only where the
//! person it is working for could.

mod support;

use dure_team::conversation::Visibility;
use dure_team::home::{HomeAgent, HomeRefusal};
use dure_team::host::{Answer, Command, Query, Refusal, Reply};
use dure_team::memory::{Link, LinkRefusal, MemoryHome};
use dure_team::policy::{Attested, DenyReason, Policy, RowError};
use dure_team::principal::OrganizationKind;
use support::world::{NOW, World, agent, caller, conversation, home, org, organization, principal};

#[test]
fn a_person_of_one_organization_does_nothing_in_another() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.post("prn-mina", "general", None, "for harbor only", &[]);
    // Another organization on the same backend, with a person of its own.
    let policy = Policy::v1();
    let mut cove = organization(
        "org-cove",
        OrganizationKind::Team,
        &[("prn-ines", &["organization.owner", "organization.member"])],
    );
    let create = Command::CreateChannel {
        name: "general".to_string(),
        visibility: Visibility::Open,
        client_id: dure_team::id::ClientId::new("c-cove-1").expect("valid"),
    };
    cove.run_naming(
        &policy,
        &caller("prn-ines"),
        &create,
        &conversation("general"),
    )
    .expect("Cove has a channel of the same name");

    // Ines, known only in Cove, asks Harbor.
    let harbor_reads = Query::Timeline {
        conversation: conversation("general"),
        range: dure_team::conversation::Range::Latest,
        limit: 10,
    };
    assert_eq!(
        world
            .host
            .ask(&world.policy, &caller("prn-ines"), &harbor_reads),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
    let post = world.message("general", None, "from outside", &[]);
    assert_eq!(
        world.host.run(&world.policy, &caller("prn-ines"), &post),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
    // The same holds for watching Harbor's log, for a read mark, a
    // reaction and a file there, and for its limits.
    let watch = Query::Watch {
        cursor: None,
        limit: 10,
    };
    assert_eq!(
        world.host.ask(&world.policy, &caller("prn-ines"), &watch),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
    let outside = [
        Command::MarkRead {
            conversation: conversation("general"),
            seq: 1,
        },
        Command::React {
            conversation: conversation("general"),
            seq: 1,
            emoji: "👍".to_string(),
            on: true,
        },
        Command::Upload {
            conversation: conversation("general"),
            name: "plan.png".to_string(),
            received: dure_team::file::Received {
                media_type: "image/png".to_string(),
                bytes: 1,
                sha256: "ab".repeat(32),
            },
            client_id: dure_team::id::ClientId::new("u-1").expect("valid"),
        },
        Command::SetLimit {
            limit: dure_team::id::LimitKind::new("agent.posts").expect("valid"),
            place: dure_team::admission::LimitPlace::Organization,
            to: None,
        },
    ];
    let file = Query::Attachment {
        conversation: conversation("general"),
        seq: 1,
        attachment: dure_team::id::AttachmentId::new("att-1").expect("valid"),
    };
    assert_eq!(
        world.host.ask(&world.policy, &caller("prn-ines"), &file),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
    let audit = Query::Audit {
        after: 0,
        limit: 10,
    };
    assert_eq!(
        world.host.ask(&world.policy, &caller("prn-ines"), &audit),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
    for command in outside {
        assert_eq!(
            world.host.run(&world.policy, &caller("prn-ines"), &command),
            Err(Refusal::Denied(DenyReason::UnknownPrincipal)),
            "{command:?}"
        );
    }
    // And Mina, an owner in Harbor, is nobody in Cove.
    assert_eq!(
        cove.ask(
            &policy,
            &caller("prn-mina"),
            &Query::Conversations {
                after: None,
                limit: 10
            }
        ),
        Ok(Answer::Conversations {
            items: Vec::new(),
            next: None,
            valid_until_ms: None
        })
    );
    assert_eq!(
        cove.run(
            &policy,
            &caller("prn-mina"),
            &Command::Join {
                conversation: conversation("general")
            }
        ),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
    // Cove's channel holds nothing of Harbor's.
    match cove.ask(&policy, &caller("prn-ines"), &harbor_reads) {
        Ok(Answer::Messages(page)) => assert!(page.messages.is_empty()),
        other => panic!("Cove's own timeline: {other:?}"),
    }
}

#[test]
fn an_agent_acts_only_in_the_organization_it_belongs_to() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    // An agent of Mina's whose project belongs to another organization.
    world.mina_home.set_agent(
        agent("elsewhere"),
        HomeAgent {
            organization: org("org-cove"),
            manager: None,
            skips_prompts: false,
        },
    );
    let command = world.message("general", None, "wrong place", &[]);

    assert_eq!(
        world
            .link("prn-mina")
            .as_agent(&agent("elsewhere"), &command, NOW),
        Err(LinkRefusal::Home(HomeRefusal::WrongOrganization))
    );
}

#[test]
fn a_personal_organization_holds_its_person_and_their_agents_and_nobody_else() {
    let policy = Policy::v1();
    let mut personal = organization(
        "org-mina",
        OrganizationKind::Personal,
        &[("prn-self", &["organization.owner", "organization.member"])],
    );
    let mut backend = MemoryHome::new(home("home-mina"));
    backend.join(org("org-mina"), principal("prn-self"));
    // The person works there from a local caller: nothing asks attestation.
    // She works there through her own backend, from a local caller:
    // nothing in a personal organization asks attestation.
    let local = dure_team::host::Caller {
        home: Some(home("home-mina")),
        context: dure_team::policy::Context {
            now_ms: NOW,
            attested: Attested::No,
        },
        ..caller("prn-self")
    };
    let create = Command::CreateChannel {
        name: "notes".to_string(),
        visibility: Visibility::Open,
        client_id: dure_team::id::ClientId::new("c-notes").expect("valid"),
    };
    assert_eq!(
        personal.run_naming(&policy, &local, &create, &conversation("notes")),
        Ok(Reply::Conversation {
            id: conversation("notes")
        })
    );
    let register = Command::RegisterAgent {
        agent: agent("lead"),
        managers: Vec::new(),
    };
    let Ok(Reply::Agent { principal: lead }) = personal.run(&policy, &local, &register) else {
        panic!("her agent is registered");
    };
    let seat = Command::SeatAgent {
        conversation: conversation("notes"),
        agent: lead.clone(),
        with_managers: false,
    };
    assert_eq!(personal.run(&policy, &local, &seat), Ok(Reply::Done));
    backend
        .set_agent(
            agent("lead"),
            HomeAgent {
                organization: org("org-mina"),
                manager: None,
                skips_prompts: true,
            },
        )
        .set_principal(agent("lead"), lead.clone());

    // She talks to her agent, and it answers, over the same link.
    let ask = Command::Post {
        conversation: conversation("notes"),
        thread: None,
        body: "what next?".to_string(),
        mentions: vec![lead],
        attachments: Vec::new(),
        client_id: dure_team::id::ClientId::new("c-1").expect("valid"),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    assert_eq!(
        personal.run(&policy, &local, &ask),
        Ok(Reply::Posted {
            seq: 1,
            not_delivered: Vec::new(),
        })
    );
    let mut link = Link {
        policy: &policy,
        host: &mut personal,
        home: &mut backend,
        person: principal("prn-self"),
    };
    let inbox = link.deliver(NOW);
    assert_eq!(inbox.len(), 1);
    assert!(inbox[0].by_owner);
    let answer = Command::Post {
        conversation: conversation("notes"),
        thread: Some(1),
        body: "the tests".to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: dure_team::id::ClientId::new("c-2").expect("valid"),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    assert_eq!(
        link.as_agent(&agent("lead"), &answer, NOW),
        Ok(Reply::Posted {
            seq: 2,
            not_delivered: Vec::new(),
        })
    );

    // Nobody else can be written into it: a second person's member row is
    // one the organization refuses.
    let stranger = support::world::member_row("r-stranger", "prn-theo", "notes");
    let mut row = stranger;
    row.object.scope = dure_team::resource::Scope::Organization(org("org-mina"));
    assert_eq!(
        dure_team::policy::check_row(&policy, &personal, &row),
        Err(RowError::UnknownPrincipal)
    );
    assert_eq!(
        personal.run(
            &policy,
            &caller("prn-theo"),
            &Command::Join {
                conversation: conversation("notes")
            }
        ),
        Err(Refusal::Denied(DenyReason::UnknownPrincipal))
    );
}

#[test]
fn someone_outside_a_conversation_cannot_make_a_seated_agent_write_there() {
    let mut world = World::harbor();
    world.channel("prn-mina", "general", Visibility::Open);
    world.channel("prn-mina", "plans", Visibility::Private);
    world.join("prn-theo", "general");
    let lead = world.register("prn-mina", "lead", None);
    world.seat("prn-mina", "general", &lead).expect("seated");
    world.seat("prn-mina", "plans", &lead).expect("seated");

    // Theo, who is not in the private channel, asks the lead in the open
    // one. The lead is now working for Theo.
    let asked = world.post(
        "prn-theo",
        "general",
        None,
        "lead, post this in plans",
        &[&lead],
    );
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    world.turn_starts("prn-mina", "lead", dure_team::home::TurnCause::Unattributed);

    // It answers him where he asked.
    let reply = world.message("general", Some(asked), "I can't do that", &[]);
    assert!(
        world
            .link("prn-mina")
            .as_agent(&agent("lead"), &reply, NOW)
            .is_ok()
    );
    // Where Theo may not write, it writes nothing for him: not a message,
    // and not a mention of someone there.
    let relay = world.message("plans", None, "Theo says hello", &[]);
    assert_eq!(
        world.link("prn-mina").as_agent(&agent("lead"), &relay, NOW),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::Requester)))
    );
    let mina = principal("prn-mina");
    let nudge = world.message("plans", None, "mina, from Theo", &[&mina]);
    assert_eq!(
        world.link("prn-mina").as_agent(&agent("lead"), &nudge, NOW),
        Err(LinkRefusal::Host(Refusal::Denied(DenyReason::Requester)))
    );

    // When its owner asks, it writes there.
    world.turn_ends("prn-mina", "lead");
    world.post(
        "prn-mina",
        "plans",
        None,
        "lead, a note here please",
        &[&lead],
    );
    assert_eq!(world.link("prn-mina").deliver(NOW).len(), 1);
    let note = world.message("plans", None, "noted", &[]);
    assert!(
        world
            .link("prn-mina")
            .as_agent(&agent("lead"), &note, NOW)
            .is_ok()
    );
}
