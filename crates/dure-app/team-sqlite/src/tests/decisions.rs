//! What the person decided for a project (#2846) in the file: kept as the
//! in-memory host keeps it, and a number taken away is never given again,
//! also once the file was opened again, nor to two keeps at once.

use std::collections::BTreeMap;

use dure_team::ask::{Answers, AskAnswer, AskOption, AskResponse, Question};
use dure_team::host::{Answer, Command, Query, Reply};
use dure_team::id::{ClientId, PrincipalId, ResourceId};

use super::kept::{acting, local, own_agent};
use super::support::{Both, HARBOR, NOW, Runner, look, org, run};
use crate::error::StoreError;
use crate::store::TeamStore;

const PROJECT: &str = "/work/harbor/.git";

fn choice() -> Question {
    let option = |id: &str, label: &str| AskOption {
        id: id.to_string(),
        label: label.to_string(),
        description_markdown: None,
    };
    Question {
        response: Some(AskResponse::Select {
            options: vec![option("keep", "Keep"), option("fresh", "Start fresh")],
            min_selections: 1,
            max_selections: 1,
        }),
        project: Some(PROJECT.to_string()),
        ..Question::default()
    }
}

fn post(
    dm: &ResourceId,
    id: &str,
    body: &str,
    ask: Option<Question>,
    answers: Option<Answers>,
) -> Command {
    Command::Post {
        conversation: dm.clone(),
        thread: None,
        body: body.to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: ClientId::new(id).expect("a client id"),
        ask: ask.map(Box::new),
        answers: answers.map(Box::new),
        replaces: None,
        signed: None,
    }
}

/// `count` questions of the agent `lead`, each answered on its card, by
/// their sequence numbers: question `n` asks "Question n?".
async fn answered(
    both: &mut Both,
    mina: &PrincipalId,
    lead: &PrincipalId,
    dm: &ResourceId,
    count: u64,
) -> Vec<u64> {
    let agent = acting(mina, lead, NOW);
    let person = local(mina, NOW);
    let mut asked = Vec::new();
    for n in 1..=count {
        let ask = post(
            dm,
            &format!("q-{n}"),
            &format!("Question {n}?"),
            Some(choice()),
            None,
        );
        let Ok(Reply::Posted { seq, .. }) = both.run(&agent, &ask).await else {
            panic!("asked");
        };
        let chose = Answers {
            seq,
            value: Some(AskAnswer::Select {
                option_ids: vec!["fresh".to_string()],
            }),
        };
        let answer = post(dm, &format!("a-{n}"), "", None, Some(chose));
        assert!(matches!(
            both.run(&person, &answer).await,
            Ok(Reply::Posted { .. })
        ));
        asked.push(seq);
    }
    asked
}

#[tokio::test]
async fn decisions_are_kept_and_a_number_is_never_given_twice() {
    let (mut both, mina) = Both::personal().await;
    let (lead, dm) = own_agent(&mut both, &mina, "lead").await;
    let person = local(&mina, NOW);
    let asked = answered(&mut both, &mina, &lead, &dm, 3).await;
    let keep = |seq: u64| Command::KeepDecision {
        conversation: dm.clone(),
        seq,
    };
    let decided = |number: u64| Ok(Reply::Decided { number, left: None });
    assert_eq!(both.run(&person, &keep(asked[0])).await, decided(1));
    assert_eq!(both.run(&person, &keep(asked[1])).await, decided(2));
    let remove = Command::RemoveDecision { number: 2 };
    assert_eq!(both.run(&person, &remove).await, Ok(Reply::Done));
    both.reopen().await;
    assert_eq!(both.run(&person, &keep(asked[2])).await, decided(3));
    let read = Query::Decisions {
        project: PROJECT.to_string(),
    };
    let Ok(Answer::Decisions(kept)) = both.ask(&person, &read).await else {
        panic!("she reads them");
    };
    let kept: Vec<(u64, &str, &str)> = kept
        .iter()
        .map(|decision| {
            (
                decision.number,
                decision.question.as_str(),
                decision.answer.as_str(),
            )
        })
        .collect();
    assert_eq!(
        kept,
        vec![
            (1, "Question 1?", "Start fresh"),
            (3, "Question 3?", "Start fresh")
        ]
    );
}

/// Keeps that race (the Dure lead's store check on #3375): one store decides
/// and stores one command at a time, so each keep gets a number of its own
/// and its own words; and a second connection to the file is refused before
/// it reads or writes anything, so it overwrites no decision.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn keeps_at_once_get_numbers_of_their_own_and_a_second_connection_writes_nothing() {
    let (mut both, mina) = Both::personal().await;
    let (lead, dm) = own_agent(&mut both, &mina, "lead").await;
    let asked = answered(&mut both, &mina, &lead, &dm, 8).await;
    let keeps: Vec<_> = asked
        .iter()
        .map(|&seq| {
            let (store, person) = (both.store.clone(), local(&mina, NOW));
            let keep = Command::KeepDecision {
                conversation: dm.clone(),
                seq,
            };
            tokio::spawn(async move { (seq, run(&store, person, keep).await) })
        })
        .collect();
    let words: BTreeMap<u64, String> = (asked.iter().enumerate())
        .map(|(at, &seq)| (seq, format!("Question {}?", at + 1)))
        .collect();
    let mut given = BTreeMap::new();
    for keep in keeps {
        let (seq, kept) = keep.await.expect("it ran");
        let Ok(Ok(Reply::Decided { number, left: None })) = kept else {
            panic!("kept: {kept:?}");
        };
        assert_eq!(given.insert(number, seq), None, "{number} given twice");
    }
    assert_eq!(
        given.keys().copied().collect::<Vec<_>>(),
        (1..=8).collect::<Vec<_>>()
    );
    let before = kept(&both.store).await;
    let own: BTreeMap<_, _> = (given.iter())
        .map(|(&number, &seq)| (number, (seq, words[&seq].clone())))
        .collect();
    assert_eq!(before, own, "each holds the question it came from");

    let second = TeamStore::open(
        both.directory.path(),
        org(HARBOR),
        Runner::default().ports(),
    );
    assert!(matches!(second.await, Err(StoreError::InUse)));
    assert_eq!(kept(&both.store).await, before);
}

/// The project's decisions in the file, by number: where each came from and
/// what it asked.
async fn kept(store: &TeamStore) -> BTreeMap<u64, (u64, String)> {
    let kept = look(store, |facts| {
        let decisions = facts.decisions(PROJECT, 20).into_iter();
        decisions
            .map(|decision| (decision.number, (decision.seq, decision.question)))
            .collect()
    });
    kept.await.expect("read")
}
