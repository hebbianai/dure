//! A personal workspace's agents and the messages on their way to them
//! (#2651), asked of the in-memory host and of this store alike.

use dure_team::conversation::{Delivery, Visibility};
use dure_team::host::{Acting, Caller, Change, Command, HostFacts, Reply, Settlement};
use dure_team::id::{
    AgentRef, ClientId, DeliveryId, HomeId, PrincipalId, PrincipalKind, ResourceId,
};
use dure_team::policy::{Attested, Context, PolicyFacts};
use dure_team::principal::{PrincipalFacts, Standing};

use super::support::{Both, NOW, look, stored};

fn home() -> HomeId {
    HomeId::new("home-mina").expect("a home id")
}

fn agent(name: &str) -> AgentRef {
    AgentRef::new(name).expect("an agent ref")
}

/// The person, through their own backend's local link.
fn local(person: &PrincipalId) -> Caller {
    Caller {
        principal: person.clone(),
        device: None,
        home: Some(home()),
        acting: None,
        context: Context {
            now_ms: NOW,
            attested: Attested::No,
        },
    }
}

fn acting(person: &PrincipalId, agent: &PrincipalId) -> Caller {
    Caller {
        acting: Some(Acting {
            agent: agent.clone(),
            for_delivery: None,
        }),
        ..local(person)
    }
}

fn post(notes: &ResourceId, thread: Option<u64>, body: &str, mentions: &[&PrincipalId]) -> Command {
    Command::Post {
        conversation: notes.clone(),
        thread,
        body: body.to_string(),
        mentions: mentions.iter().map(|it| (*it).clone()).collect(),
        attachments: Vec::new(),
        client_id: ClientId::new(format!("c-{}", body.len())).expect("a client id"),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    }
}

async fn register(both: &mut Both, person: &PrincipalId, name: &str) -> PrincipalId {
    let register = Command::RegisterAgent {
        agent: agent(name),
        managers: Vec::new(),
    };
    match both.run(&local(person), &register).await {
        Ok(Reply::Agent { principal }) => principal,
        other => panic!("{name} is registered: {other:?}"),
    }
}

/// What both say of the agents and their deliveries.
async fn agree(both: &Both, agents: &[(&PrincipalId, &str)]) -> Vec<Delivery> {
    let pending = HostFacts::pending_deliveries(&both.memory, &home(), None, 10);
    for (principal, name) in agents {
        let (principal, name) = ((*principal).clone(), agent(name));
        let expected = (
            HostFacts::agent_principal(&both.memory, &home(), &name),
            HostFacts::agent_home(&both.memory, &principal),
            HostFacts::managers(&both.memory, &principal),
            HostFacts::queued(&both.memory, &principal, 10),
            PolicyFacts::principal(&both.memory, &principal),
        );
        let seen = look(&both.store, move |facts| {
            (
                facts.agent_principal(&home(), &name),
                facts.agent_home(&principal),
                facts.managers(&principal),
                facts.queued(&principal, 10),
                facts.principal(&principal),
            )
        });
        assert_eq!(seen.await.expect("looked"), expected);
    }
    let each: Vec<Option<Delivery>> = pending
        .iter()
        .map(|it| HostFacts::delivery(&both.memory, &it.id))
        .collect();
    let ids: Vec<_> = pending.iter().map(|it| it.id.clone()).collect();
    // A reader goes on past the first: both give what was made after it.
    let first = ids.first().cloned();
    let past_first = HostFacts::pending_deliveries(&both.memory, &home(), first.as_ref(), 10);
    assert_eq!(past_first, pending.get(1..).unwrap_or_default());
    let seen = look(&both.store, move |facts| {
        let each: Vec<Option<Delivery>> = ids.iter().map(|id| facts.delivery(id)).collect();
        let past_first = facts.pending_deliveries(&home(), first.as_ref(), 10);
        (
            facts.pending_deliveries(&home(), None, 10),
            each,
            past_first,
        )
    });
    assert_eq!(
        seen.await.expect("looked"),
        (pending.clone(), each, past_first)
    );
    pending
}

/// The text each delivery still keeps a copy of, as both say it.
async fn bodies(both: &Both, ids: &[DeliveryId]) -> Vec<Option<String>> {
    let remembered: Vec<Option<String>> = ids
        .iter()
        .map(|id| HostFacts::delivery(&both.memory, id).map(|it| it.body))
        .collect();
    let ids = ids.to_vec();
    let stored = look(&both.store, move |facts| {
        let bodies = ids.iter().map(|id| facts.delivery(id).map(|it| it.body));
        bodies.collect::<Vec<_>>()
    });
    assert_eq!(stored.await.expect("looked"), remembered);
    remembered
}

/// The store keeps who its agents are, where they run, who manages them, and
/// what is on its way to them, and says so as the in-memory host does: also
/// once the file is opened again.
#[tokio::test]
async fn a_personal_workspace_keeps_its_agents_and_their_deliveries() {
    let (mut both, mina) = Both::personal().await;
    let create = Command::CreateChannel {
        name: "notes".to_string(),
        visibility: Visibility::Open,
        client_id: ClientId::new("c-notes").expect("a client id"),
    };
    let Ok(Reply::Conversation { id: notes }) = both.run(&local(&mina), &create).await else {
        panic!("notes is made");
    };
    let lead = register(&mut both, &mina, "lead").await;
    let reviewer = register(&mut both, &mina, "reviewer").await;
    // Registered again, an agent keeps its principal.
    assert_eq!(register(&mut both, &mina, "lead").await, lead);
    let managed = Command::SetManagers {
        agent: reviewer.clone(),
        managers: vec![lead.clone()],
    };
    assert_eq!(both.run(&local(&mina), &managed).await, Ok(Reply::Done));
    let seat = Command::SeatAgent {
        conversation: notes.clone(),
        agent: reviewer.clone(),
        with_managers: true,
    };
    assert_eq!(both.run(&local(&mina), &seat).await, Ok(Reply::Done));

    // The lead posts; Mina answers in its thread, and names the reviewer.
    let posted = both
        .run(&acting(&mina, &lead), &post(&notes, None, "done", &[]))
        .await;
    assert!(
        matches!(posted, Ok(Reply::Posted { seq: 1, .. })),
        "{posted:?}"
    );
    let answer = post(&notes, Some(1), "thanks, now review it", &[&reviewer]);
    let answered = both.run(&local(&mina), &answer).await;
    assert!(
        matches!(answered, Ok(Reply::Posted { seq: 2, .. })),
        "{answered:?}"
    );
    let agents = [(&lead, "lead"), (&reviewer, "reviewer")];
    let pending = agree(&both, &agents).await;
    let reached: Vec<&PrincipalId> = pending.iter().map(|it| &it.principal).collect();
    assert_eq!(reached.len(), 2, "{pending:?}");
    assert!(reached.contains(&&lead) && reached.contains(&&reviewer));

    // Its backend says one was taken: it waits no more.
    let settle = Command::Settle {
        delivery: pending[0].id.clone(),
        settlement: Settlement::Taken,
    };
    assert!(both.run(&local(&mina), &settle).await.is_ok());
    assert_eq!(agree(&both, &agents).await.len(), 1);
    let read = both
        .store
        .message_deliveries(notes.clone(), vec![2, 2])
        .await
        .unwrap();
    assert_eq!(read.len(), 2);
    assert_eq!(read[0].id, pending[0].id);
    assert_eq!(read[1].id, pending[1].id);
    assert_eq!(read[0].state, dure_team::conversation::DeliveryState::Taken);
    assert!(
        both.store
            .message_deliveries(notes.clone(), vec![])
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        both.store
            .message_deliveries(notes.clone(), vec![2; 201])
            .await
            .is_err()
    );
    // Settled, it keeps no copy of the text; the one on its way still does.
    let ids: Vec<DeliveryId> = pending.iter().map(|it| it.id.clone()).collect();
    let [taken, waiting] = <[_; 2]>::try_from(bodies(&both, &ids).await).expect("two");
    assert_eq!(taken, Some(String::new()));
    assert!(waiting.is_some_and(|text| !text.is_empty()));

    both.reopen().await;
    assert_eq!(agree(&both, &agents).await.len(), 1);

    // Mina deletes her answer. Neither delivery made of it keeps its text,
    // the one taken already too, and both stay as records.
    let delete = Command::Delete {
        conversation: notes,
        seq: 2,
        signed: None,
    };
    assert_eq!(both.run(&local(&mina), &delete).await, Ok(Reply::Done));
    let gone = [Some(String::new()), Some(String::new())];
    assert_eq!(bodies(&both, &ids).await, gone);
    assert_eq!(agree(&both, &agents).await.len(), 1);
}

/// One agent stands once in a workspace: the rules find the principal it has
/// before they make one, and the file takes no second one for it, which one
/// mention would wake twice.
#[tokio::test]
async fn an_agent_has_one_principal_in_the_file_too() {
    let (mut both, mina) = Both::personal().await;
    let lead = register(&mut both, &mina, "lead").await;
    assert_eq!(register(&mut both, &mina, "lead").await, lead);
    let scope = PolicyFacts::principal(&both.memory, &lead)
        .expect("the lead")
        .scope;
    let added = |id: &str, name: &str| Change::AddAgent {
        id: PrincipalId::new(id).expect("a principal id"),
        facts: PrincipalFacts {
            scope: scope.clone(),
            kind: PrincipalKind::new(PrincipalKind::AGENT).expect("a kind"),
            standing: Standing::Active,
            owner: Some(mina.clone()),
            expires_at_ms: None,
        },
        home: home(),
        agent: agent(name),
    };
    let refused = stored(&both.store, vec![added("prn-lead-again", "lead")]).await;
    assert!(refused.is_err(), "{refused:?}");
    let found = look(&both.store, |facts| {
        facts.agent_principal(&home(), &agent("lead"))
    });
    assert_eq!(found.await.expect("looked"), Some(lead.clone()));
    // Another agent of the same home is one of its own.
    let other = stored(&both.store, vec![added("prn-reviewer", "reviewer")]).await;
    assert!(other.is_ok(), "{other:?}");
}

/// A file a build before this kept: its settled deliveries' copies of the
/// text go when it is opened, and its agents are found as they were.
#[tokio::test]
async fn deliveries_settled_before_lose_their_text_when_the_file_opens() {
    let (mut both, mina) = Both::personal().await;
    let create = Command::CreateChannel {
        name: "notes".to_string(),
        visibility: Visibility::Open,
        client_id: ClientId::new("c-notes").expect("a client id"),
    };
    let Ok(Reply::Conversation { id: notes }) = both.run(&local(&mina), &create).await else {
        panic!("notes is made");
    };
    let lead = register(&mut both, &mina, "lead").await;
    let seat = Command::SeatAgent {
        conversation: notes.clone(),
        agent: lead.clone(),
        with_managers: false,
    };
    assert_eq!(both.run(&local(&mina), &seat).await, Ok(Reply::Done));
    let asked = post(&notes, None, "look at the build", &[&lead]);
    assert!(both.run(&local(&mina), &asked).await.is_ok());
    let [pending] = <[_; 1]>::try_from(agree(&both, &[(&lead, "lead")]).await).expect("one");
    let settle = Command::Settle {
        delivery: pending.id.clone(),
        settlement: Settlement::Taken,
    };
    assert!(both.run(&local(&mina), &settle).await.is_ok());

    // As the version before left it: the text kept, the index not unique.
    both.reopen_before_13(
        "UPDATE delivery SET body = 'look at the build';
         DROP INDEX agent_at_home;
         CREATE INDEX agent_at_home ON agent (home, agent, principal);
         DROP TABLE home_seen;
         DROP TABLE home_held;
         DROP TABLE home_turn;
         PRAGMA user_version = 10;",
    )
    .await;
    let kept = look(&both.store, {
        let id = pending.id.clone();
        move |facts| facts.delivery(&id).map(|it| (it.body, it.state))
    });
    let (text, state) = kept.await.expect("looked").expect("the delivery");
    assert_eq!(text, "");
    assert_eq!(state, dure_team::conversation::DeliveryState::Taken);
    assert_eq!(register(&mut both, &mina, "lead").await, lead);
}
