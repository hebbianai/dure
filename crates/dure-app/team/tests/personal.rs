//! A personal workspace (#2651): one person and the agents they own, founded
//! by the backend that runs those agents, with nothing to seal and nobody
//! else, ever.

mod support;

use dure_team::conversation::{Range, Visibility};
use dure_team::host::feature::{AGENTS, JOIN, MEMBERS, PERSONAL_FEATURES, SIGNATURES};
use dure_team::host::{Acting, Answer, Caller, Command, Query, Refusal, Reply};
use dure_team::id::{ClientId, PrincipalId};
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
        signed: None,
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
