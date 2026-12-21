//! What the person decided for a project (#2846) in the file: kept as the
//! in-memory host keeps it, and a number taken away is never given again,
//! also once the file was opened again.

use dure_team::ask::{Answers, AskAnswer, AskOption, AskResponse, Question};
use dure_team::host::{Answer, Command, Query, Reply};
use dure_team::id::{ClientId, ResourceId};

use super::kept::{acting, local, own_agent};
use super::support::{Both, NOW};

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
        signed: None,
    }
}

#[tokio::test]
async fn decisions_are_kept_and_a_number_is_never_given_twice() {
    let (mut both, mina) = Both::personal().await;
    let (lead, dm) = own_agent(&mut both, &mina, "lead").await;
    let agent = acting(&mina, &lead, NOW);
    let person = local(&mina, NOW);
    let mut asked = Vec::new();
    for n in 1..=3 {
        let ask = post(
            &dm,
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
        let answer = post(&dm, &format!("a-{n}"), "", None, Some(chose));
        assert!(matches!(
            both.run(&person, &answer).await,
            Ok(Reply::Posted { .. })
        ));
        asked.push(seq);
    }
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
    let Ok(Answer::Decisions(kept)) = both.ask(&agent, &read).await else {
        panic!("the agent reads them");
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
