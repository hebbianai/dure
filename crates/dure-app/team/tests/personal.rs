//! A personal workspace (#2651): one person and the agents they own, founded
//! by the backend that runs those agents, with nothing to seal and nobody
//! else, ever.

mod support;

use dure_team::conversation::{Range, Visibility};
use dure_team::file::Received;
use dure_team::host::feature::{AGENTS, JOIN, MEMBERS, PERSONAL_FEATURES, SIGNATURES};
use dure_team::host::{Acting, Answer, Caller, Command, Query, Refusal, Reply};
use dure_team::id::{AttachmentId, ClientId, LimitKind, PrincipalId, ResourceId};
use dure_team::identity::PublicKey;
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, Context, DenyReason, Policy, PolicyFacts};
use dure_team::principal::{OrganizationKind, Standing};
use support::world::{NOW, agent, caller, conversation, home, org, principal};

const MINA: &str = "org-mina";

/// Mina's personal workspace, as her backend founds it.
fn founded() -> (Policy, MemoryHost, PrincipalId) {
    let policy = Policy::v1();
    let mut host = MemoryHost::empty(org(MINA)).with_features(PERSONAL_FEATURES);
    let founded = host
        .found_personal(&policy, NOW, "Personal")
        .expect("founded");
    (policy, host, founded.person)
}

/// Its person, as their own backend's local link proves them: on no device,
/// and confirming nothing.
fn local(person: &PrincipalId) -> Caller {
    Caller {
        principal: person.clone(),
        device: None,
        home: Some(home("home-mina")),
        acting: None,
        context: Context {
            now_ms: NOW,
            attested: Attested::No,
        },
    }
}

fn client(id: &str) -> ClientId {
    ClientId::new(id).expect("a client id")
}

fn post(body: &str, id: &str) -> Command {
    Command::Post {
        conversation: conversation("notes"),
        thread: None,
        body: body.to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: client(id),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    }
}

/// A post in `notes` that names `named`.
fn naming(named: &PrincipalId, id: &str) -> Command {
    Command::Post {
        conversation: conversation("notes"),
        thread: None,
        body: "over to you".to_string(),
        mentions: vec![named.clone()],
        attachments: Vec::new(),
        client_id: client(id),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    }
}

/// Mina's backend, speaking for `agent`.
fn as_agent(mina: &PrincipalId, agent: &PrincipalId) -> Caller {
    Caller {
        acting: Some(Acting {
            agent: agent.clone(),
            for_delivery: None,
        }),
        ..local(mina)
    }
}

/// Makes `notes`, and an agent of Mina's backend seated there.
fn with_agent(policy: &Policy, host: &mut MemoryHost, person: &PrincipalId) -> PrincipalId {
    let create = Command::CreateChannel {
        name: "notes".to_string(),
        visibility: Visibility::Open,
        client_id: client("c-notes"),
    };
    host.run_naming(policy, &local(person), &create, &conversation("notes"))
        .expect("made");
    let register = Command::RegisterAgent {
        agent: agent("lead"),
        managers: Vec::new(),
    };
    let Ok(Reply::Agent { principal: lead }) = host.run(policy, &local(person), &register) else {
        panic!("her agent is registered");
    };
    let seat = Command::SeatAgent {
        conversation: conversation("notes"),
        agent: lead.clone(),
        with_managers: false,
    };
    assert_eq!(host.run(policy, &local(person), &seat), Ok(Reply::Done));
    lead
}

#[test]
fn a_personal_workspace_is_its_person_s_from_its_founding() {
    let (policy, mut host, mina) = founded();
    let facts = PolicyFacts::organization(&host, &org(MINA)).expect("founded");
    assert_eq!(facts.kind, OrganizationKind::Personal);
    assert_eq!(facts.person.as_ref(), Some(&mina));
    let standing = PolicyFacts::principal(&host, &mina).map(|it| it.standing);
    assert_eq!(
        standing,
        Some(Standing::Active),
        "nothing waits to be sealed"
    );

    // Her agent posts there, as itself and for her alone.
    let lead = with_agent(&policy, &mut host, &mina);
    let acting = Caller {
        acting: Some(Acting {
            agent: lead.clone(),
            for_delivery: None,
        }),
        ..local(&mina)
    };
    let posted = host.run(&policy, &acting, &post("the tests pass", "c-lead-1"));
    assert!(
        matches!(posted, Ok(Reply::Posted { seq: 1, .. })),
        "{posted:?}"
    );
    let posted = host.run(&policy, &local(&mina), &post("thanks", "c-mina-1"));
    assert!(
        matches!(posted, Ok(Reply::Posted { seq: 2, .. })),
        "{posted:?}"
    );

    let read = Query::Timeline {
        conversation: conversation("notes"),
        range: Range::Latest,
        limit: 10,
    };
    let Ok(Answer::Messages(page)) = host.ask(&policy, &local(&mina), &read) else {
        panic!("she reads her channel");
    };
    let authors: Vec<&PrincipalId> = page.messages.iter().map(|it| &it.author).collect();
    assert_eq!(authors, [&lead, &mina]);
    assert!(page.messages.iter().all(|it| it.signed.is_none()));
}

#[test]
fn a_personal_workspace_is_founded_once() {
    let (policy, mut host, _) = founded();
    assert_eq!(
        host.found_personal(&policy, NOW, "Again").err(),
        Some(Refusal::AlreadyFounded)
    );
    let invalid = MemoryHost::empty(org(MINA))
        .with_features(PERSONAL_FEATURES)
        .found_personal(&policy, NOW, " ");
    assert!(
        matches!(invalid, Err(Refusal::InvalidName(_))),
        "{invalid:?}"
    );
}

/// What a second person would need is not offered there: no membership log,
/// no invite, no join and no signature. And whoever is not its person is
/// nobody there, also when they come through a backend.
#[test]
fn nobody_else_comes_into_a_personal_workspace() {
    assert!(PERSONAL_FEATURES.contains(&AGENTS));
    for team_only in [JOIN, MEMBERS, SIGNATURES] {
        assert!(!PERSONAL_FEATURES.contains(&team_only), "{team_only}");
    }
    let (policy, mut host, mina) = founded();
    let lead = with_agent(&policy, &mut host, &mina);
    let missing = |feature: &str| Refusal::FeatureMissing {
        feature: feature.to_string(),
    };
    let refuse = Command::RefuseJoin {
        principal: principal("prn-theo"),
    };
    assert_eq!(
        host.run(&policy, &local(&mina), &refuse),
        Err(missing(JOIN))
    );
    let cancel = Command::CancelInvite {
        key: PublicKey::from_bytes([7; 32]).expect("a key"),
    };
    assert_eq!(
        host.run(&policy, &local(&mina), &cancel),
        Err(missing(JOIN))
    );
    let log = Query::Members {
        after: 0,
        superseded_after: 0,
        limit: 10,
    };
    assert_eq!(
        host.ask(&policy, &local(&mina), &log),
        Err(missing(MEMBERS))
    );

    // Theo, on his own backend, is nobody there: he cannot register an
    // agent, read, or post.
    let theo = Caller {
        home: Some(home("home-theo")),
        ..caller("prn-theo")
    };
    let unknown = Err(Refusal::Denied(DenyReason::UnknownPrincipal));
    let register = Command::RegisterAgent {
        agent: agent("bot"),
        managers: Vec::new(),
    };
    assert_eq!(host.run(&policy, &theo, &register), unknown);
    assert_eq!(host.run(&policy, &theo, &post("hi", "c-theo-1")), unknown);
    // Nor can her agent be made to act for him.
    let his = Caller {
        acting: Some(Acting {
            agent: lead,
            for_delivery: None,
        }),
        ..theo
    };
    assert_eq!(host.run(&policy, &his, &post("hi", "c-theo-2")), unknown);
}

/// An agent comes only from its person's own backend: what reaches the
/// host by no backend registers none.
#[test]
fn only_a_backend_registers_its_person_s_agents() {
    let (policy, mut host, mina) = founded();
    let register = Command::RegisterAgent {
        agent: agent("lead"),
        managers: Vec::new(),
    };
    let no_backend = Caller {
        home: None,
        ..local(&mina)
    };
    assert_eq!(
        host.run(&policy, &no_backend, &register),
        Err(Refusal::NoHome)
    );
}

/// Agents that only answer each other pause after four deliveries there,
/// sooner than in a team workspace: the person's own budgets count nothing
/// her agents ask of each other. Her writing there starts the run over.
#[test]
fn agents_that_only_answer_each_other_pause_after_four() {
    let (policy, mut host, mina) = founded();
    let lead = with_agent(&policy, &mut host, &mina);
    let register = Command::RegisterAgent {
        agent: agent("reviewer"),
        managers: Vec::new(),
    };
    let Ok(Reply::Agent {
        principal: reviewer,
    }) = host.run(&policy, &local(&mina), &register)
    else {
        panic!("her second agent is registered");
    };
    let seat = Command::SeatAgent {
        conversation: conversation("notes"),
        agent: reviewer.clone(),
        with_managers: false,
    };
    assert_eq!(host.run(&policy, &local(&mina), &seat), Ok(Reply::Done));

    let answer = |host: &mut MemoryHost, from: &PrincipalId, to: &PrincipalId, id: &str| {
        let posted = host.run(&policy, &as_agent(&mina, from), &naming(to, id));
        let Ok(Reply::Posted { not_delivered, .. }) = posted else {
            panic!("the agent posts: {posted:?}");
        };
        not_delivered
            .into_iter()
            .map(|missed| missed.limit)
            .collect::<Vec<LimitKind>>()
    };
    let run = LimitKind::new("conversation.agent_run").expect("a limit");
    let stopped: Vec<Vec<LimitKind>> = (0..5)
        .map(|at| {
            let (from, to) = if at % 2 == 0 {
                (&lead, &reviewer)
            } else {
                (&reviewer, &lead)
            };
            answer(&mut host, from, to, &format!("c-run-{at}"))
        })
        .collect();
    let four_then_paused = [vec![], vec![], vec![], vec![], vec![run]];
    assert_eq!(stopped, four_then_paused);

    let posted = host.run(&policy, &local(&mina), &post("carry on", "c-mina-1"));
    assert!(matches!(posted, Ok(Reply::Posted { .. })), "{posted:?}");
    assert_eq!(answer(&mut host, &reviewer, &lead, "c-run-5"), []);
}

/// Files go both ways between the person and their agent in their own
/// conversation. In a channel the agent is only seated in, it adds none: there
/// its person gives it that role, or nobody does.
#[test]
fn an_agent_and_its_person_send_each_other_files_in_their_conversation() {
    let (policy, mut host, mina) = founded();
    let lead = with_agent(&policy, &mut host, &mina);
    let open = Command::OpenDm {
        with: lead.clone(),
        via: None,
    };
    let Ok(Reply::Conversation { id: dm }) = host.run(&policy, &local(&mina), &open) else {
        panic!("their conversation opens");
    };
    let upload = |conversation: &ResourceId, id: &str| Command::Upload {
        conversation: conversation.clone(),
        name: "plan.png".to_string(),
        received: Received {
            media_type: "image/png".to_string(),
            bytes: 2_048,
            sha256: "ab".repeat(32),
        },
        client_id: client(id),
    };
    let carrying = |file: AttachmentId, id: &str| Command::Post {
        conversation: dm.clone(),
        thread: None,
        body: "the plan".to_string(),
        mentions: Vec::new(),
        attachments: vec![file],
        client_id: client(id),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    let fetch = |seq: u64, file: &AttachmentId| Query::Attachment {
        conversation: dm.clone(),
        seq,
        attachment: file.clone(),
    };
    let acting = as_agent(&mina, &lead);
    for (sender, reader, id) in [
        (&acting, &local(&mina), "lead"),
        (&local(&mina), &acting, "mina"),
    ] {
        let sent = host.run(&policy, sender, &upload(&dm, &format!("u-{id}")));
        let Ok(Reply::Uploaded { attachment }) = sent else {
            panic!("{id} sends a file: {sent:?}");
        };
        let posted = host.run(
            &policy,
            sender,
            &carrying(attachment.clone(), &format!("c-{id}")),
        );
        let Ok(Reply::Posted { seq, .. }) = posted else {
            panic!("{id} posts it: {posted:?}");
        };
        let fetched = host.ask(&policy, reader, &fetch(seq, &attachment));
        assert!(matches!(fetched, Ok(Answer::Attachment(_))), "{fetched:?}");
    }

    // Opening it again gives nothing twice.
    let again = host.run(&policy, &local(&mina), &open);
    assert_eq!(again, Ok(Reply::Conversation { id: dm.clone() }));

    let in_notes = host.run(&policy, &acting, &upload(&conversation("notes"), "u-notes"));
    assert_eq!(in_notes, Err(Refusal::Denied(DenyReason::NoGrant)));
}
