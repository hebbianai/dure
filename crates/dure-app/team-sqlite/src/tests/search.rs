//! Search in the file (#3270): it finds what the in-memory host finds, in the
//! same order and pages. [`Both`] holds each answer of the one against the
//! other.

use dure_team::conversation::ConversationKind;
use dure_team::host::{Answer, Command, Hits, Query, Reply, SearchCursor};
use dure_team::id::{ClientId, ResourceId};

use super::kept::{acting, local, own_agent};
use super::support::{Both, NOW, channel};

fn post(conversation: &ResourceId, at_ms: i64, body: &str) -> Command {
    Command::Post {
        conversation: conversation.clone(),
        thread: None,
        body: body.to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: ClientId::new(format!("{conversation}-{at_ms}")).expect("a client id"),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    }
}

fn search(text: &str, before: Option<SearchCursor>, limit: usize) -> Query {
    Query::Search {
        text: text.to_string(),
        kinds: vec![ConversationKind::Dm],
        conversation: None,
        before,
        limit,
    }
}

fn found(answer: Result<Answer, dure_team::host::Refusal>) -> Hits {
    match answer {
        Ok(Answer::Found(hits)) => hits,
        other => panic!("found: {other:?}"),
    }
}

fn bodies(hits: &Hits) -> Vec<&str> {
    hits.hits.iter().map(|hit| hit.body.as_str()).collect()
}

#[tokio::test]
async fn an_older_reply_is_found_after_other_agents_answered() {
    let (mut both, mina) = Both::personal().await;
    let (fixer, fixing) = own_agent(&mut both, &mina, "agent-fixer").await;
    let (docs, writing) = own_agent(&mut both, &mina, "agent-docs").await;
    let said = [
        (None, &fixing, "Why does the pool close?"),
        (
            Some(&fixer),
            &fixing,
            "ECONNREFUSED on port 5432: the pool closed early.",
        ),
        (None, &writing, "Look at the pool page"),
        (Some(&docs), &writing, "연결 풀 문서를 고쳤습니다."),
        (Some(&docs), &writing, "The pool page is published."),
    ];
    for (at, (agent, conversation, body)) in (NOW..).step_by(1_000).zip(said) {
        let who = match agent {
            Some(agent) => acting(&mina, agent, at),
            None => local(&mina, at),
        };
        let posted = both.run(&who, &post(conversation, at, body)).await;
        posted.expect("posted");
    }
    let person = local(&mina, NOW + 9_000);

    // Every word, in any case and any script, newest first.
    let refused = found(
        both.ask(&person, &search("econnrefused POOL", None, 50))
            .await,
    );
    assert_eq!(bodies(&refused), [said[1].2]);
    assert_eq!((refused.next, refused.complete), (None, true));
    let korean = found(both.ask(&person, &search("문서 연결", None, 50)).await);
    assert_eq!(bodies(&korean), [said[3].2]);
    let nothing = found(both.ask(&person, &search("pool 50%_", None, 50)).await);
    assert!(nothing.hits.is_empty());

    // Its pages follow one another across the conversations.
    let first = found(both.ask(&person, &search("pool", None, 3)).await);
    assert_eq!(bodies(&first), [said[4].2, said[2].2, said[1].2]);
    let rest = found(both.ask(&person, &search("pool", first.next, 3)).await);
    assert_eq!(bodies(&rest), vec![said[0].2]);
    assert_eq!(rest.next, None);

    // What is said in a channel takes no place among them.
    let made = both.run(&person, &channel("general")).await;
    let Ok(Reply::Conversation { id: general }) = made else {
        panic!("the channel is made: {made:?}");
    };
    for at in 0..3 {
        let said = post(&general, NOW + 10_000 + at, "a pool party");
        both.run(&person, &said).await.expect("posted");
    }
    let direct = found(both.ask(&person, &search("pool", None, 3)).await);
    assert_eq!(bodies(&direct), [said[4].2, said[2].2, said[1].2]);

    // What was deleted is not found.
    let delete = Command::Delete {
        conversation: fixing.clone(),
        seq: 1,
        signed: None,
    };
    both.run(&person, &delete).await.expect("deleted");
    let left = found(both.ask(&person, &search("pool close", None, 50)).await);
    assert_eq!(bodies(&left), [said[1].2]);

    // An agent finds only what was said where it is.
    let agent = acting(&mina, &docs, NOW + 9_000);
    let its = found(both.ask(&agent, &search("pool", None, 50)).await);
    assert_eq!(bodies(&its), [said[4].2, said[2].2]);
}
