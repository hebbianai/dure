//! Newer versions of a file (#4573), kept in the file as the in-memory host
//! keeps them.

use dure_team::conversation::Replaces;
use dure_team::host::{Caller, Command, HostFacts, Reply};
use dure_team::id::{ClientId, PrincipalId, ResourceId};

use super::kept::{acting, local, own_agent};
use super::support::{Both, NOW, look};

/// `caller` sends `plan.png`, as a newer version of `replaces`.
async fn plan(
    both: &mut Both,
    caller: &Caller,
    dm: &ResourceId,
    replaces: Option<u64>,
    id: &str,
) -> u64 {
    let file = both
        .upload(caller, dm, "plan.png", id.as_bytes(), &format!("u-{id}"))
        .await
        .expect("uploaded");
    let Reply::Uploaded { attachment } = file else {
        panic!("uploaded: {file:?}");
    };
    let post = Command::Post {
        conversation: dm.clone(),
        thread: None,
        body: format!("the plan, {id}"),
        mentions: Vec::new(),
        attachments: vec![attachment],
        client_id: ClientId::new(format!("c-{id}")).expect("a client id"),
        ask: None,
        answers: None,
        replaces,
        signed: None,
    };
    match both.run(caller, &post).await {
        Ok(Reply::Posted { seq, .. }) => seq,
        other => panic!("posted: {other:?}"),
    }
}

/// What both say of the versions in `dm` of the message `first`: the newest,
/// how many were replaced, the agent's last message and its last `plan.png`.
async fn versions(
    both: &Both,
    dm: &ResourceId,
    agent: &PrincipalId,
    first: u64,
) -> (Option<u64>, u64, Option<u64>, Option<u64>) {
    let (dm, agent) = (dm.clone(), agent.clone());
    let say = move |facts: &dyn HostFacts| {
        (
            facts.newest_version(&dm, first),
            facts.replaced_after(&dm, 0),
            facts.last_by(&dm, &agent),
            facts.file_sent_before(&dm, &agent, "plan.png", 100),
        )
    };
    let expected = say(&both.memory);
    let kept = look(&both.store, say).await.expect("looked");
    assert_eq!(kept, expected);
    kept
}

#[tokio::test]
async fn the_versions_of_a_file_are_one_chain_in_the_file_too() {
    let (mut both, mina) = Both::personal().await;
    let (lead, dm) = own_agent(&mut both, &mina, "lead").await;
    let as_lead = acting(&mina, &lead, NOW);
    let first = plan(&mut both, &as_lead, &dm, None, "one").await;
    assert_eq!(
        versions(&both, &dm, &lead, first).await,
        (None, 0, Some(1), Some(1))
    );
    plan(&mut both, &as_lead, &dm, Some(first), "two").await;
    let third = plan(&mut both, &as_lead, &dm, Some(first), "three").await;
    both.reopen().await;
    assert_eq!(
        versions(&both, &dm, &lead, first).await,
        (Some(third), 2, Some(3), Some(3))
    );
    let place = dm.clone();
    let kept = look(&both.store, move |facts| facts.message(&place, third));
    let kept = kept.await.expect("looked").expect("the message");
    assert_eq!(
        kept.replaces,
        Some(Replaces {
            seq: 2,
            first,
            earlier: 2,
        })
    );

    let delete = Command::Delete {
        conversation: dm.clone(),
        seq: third,
        signed: None,
    };
    both.run(&as_lead, &delete).await.expect("deleted");
    assert_eq!(
        versions(&both, &dm, &lead, first).await,
        (Some(2), 1, Some(3), Some(2))
    );
    let own = local(&mina, NOW);
    let post = super::support::post(&dm, None, "thanks");
    both.run(&own, &post).await.expect("posted");
    assert_eq!(versions(&both, &dm, &mina, first).await.2, Some(4));
}
