//! Verifiable quotes and verified person-origin persistence (#5695) in SQLite:
//! behaves identically to the in-memory host and survives reopening the store file.

use dure_team::ask::{Answers, AskAnswer, AskOption, AskResponse, Question};
use dure_team::conversation::PersonOrigin;
use dure_team::host::{Answer, Command, Query, Refusal, Reply};
use dure_team::id::{ClientId, ResourceId};

use super::kept::{acting, local, own_agent};
use super::support::{Both, NOW};

fn permission_choice() -> Question {
    let option = |id: &str, label: &str| AskOption {
        id: id.to_string(),
        label: label.to_string(),
        description_markdown: None,
    };
    Question {
        response: Some(AskResponse::Select {
            options: vec![option("1", "Approve"), option("2", "Deny")],
            min_selections: 1,
            max_selections: 1,
        }),
        permission: true,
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
        client_id: ClientId::new(id).expect("client id"),
        ask: ask.map(Box::new),
        answers: answers.map(Box::new),
        replaces: None,
        signed: None,
    }
}

#[tokio::test]
async fn quotes_match_memory_host_and_survive_reopen() {
    let (mut both, mina) = Both::personal().await;
    let (lead, dm) = own_agent(&mut both, &mina, "lead").await;
    let (worker, _worker_dm) = own_agent(&mut both, &mina, "worker").await;
    let person = local(&mina, NOW);
    let lead_caller = acting(&mina, &lead, NOW);
    let worker_caller = acting(&mina, &worker, NOW);

    // An unverified person post (not proved from app or phone) still posts,
    // but cannot be quoted in either store.
    let Ok(Reply::Posted {
        seq: unverified_seq,
        ..
    }) = both
        .run(
            &person,
            &post(&dm, "p-unverified", "Unverified words", None, None),
        )
        .await
    else {
        panic!("unverified post");
    };
    assert_eq!(
        both.run(
            &lead_caller,
            &Command::Quote {
                conversation: dm.clone(),
                seq: unverified_seq,
            },
        )
        .await,
        Err(Refusal::InvalidQuote("unverified_origin".into()))
    );

    // Verified App answer to a permission question can be quoted by either seq.
    let Ok(Reply::Posted { seq: q_seq, .. }) = both
        .run(
            &lead_caller,
            &post(
                &dm,
                "q-1",
                "May we deploy staging?",
                Some(permission_choice()),
                None,
            ),
        )
        .await
    else {
        panic!("question posted");
    };
    let Ok(Reply::Posted { seq: a_seq, .. }) = both
        .run_from_person(
            &person,
            &post(
                &dm,
                "a-1",
                "",
                None,
                Some(Answers {
                    seq: q_seq,
                    value: Some(AskAnswer::Select {
                        option_ids: vec!["1".to_string()],
                    }),
                }),
            ),
            PersonOrigin::App,
        )
        .await
    else {
        panic!("answer posted");
    };

    let Ok(Reply::Quoted { id: from_q }) = both
        .run(
            &lead_caller,
            &Command::Quote {
                conversation: dm.clone(),
                seq: q_seq,
            },
        )
        .await
    else {
        panic!("quoted from question");
    };
    let Ok(Reply::Quoted { id: from_a }) = both
        .run(
            &lead_caller,
            &Command::Quote {
                conversation: dm.clone(),
                seq: a_seq,
            },
        )
        .await
    else {
        panic!("quoted from answer");
    };
    assert_eq!(from_q, from_a);

    // Verified Phone message can also be quoted.
    let Ok(Reply::Posted { seq: phone_seq, .. }) = both
        .run_from_person(
            &person,
            &post(&dm, "p-phone", "Looks good from phone.", None, None),
            PersonOrigin::Phone,
        )
        .await
    else {
        panic!("phone post");
    };
    let Ok(Reply::Quoted { id: phone_quote }) = both
        .run(
            &lead_caller,
            &Command::Quote {
                conversation: dm.clone(),
                seq: phone_seq,
            },
        )
        .await
    else {
        panic!("quoted phone message");
    };

    // Worker cannot read lead's DM, yet resolves both quotes identically in both stores.
    let Ok(Answer::Quote(resolved)) = both
        .ask(&worker_caller, &Query::Quote { id: from_q.clone() })
        .await
    else {
        panic!("worker resolved quote");
    };
    assert_eq!(resolved.body, "Approve");
    assert_eq!(resolved.author.origin, Some(PersonOrigin::App));
    assert!(resolved.question.as_ref().is_some_and(|q| q.permission));

    let Ok(Answer::Quote(phone_resolved)) = both
        .ask(
            &worker_caller,
            &Query::Quote {
                id: phone_quote.clone(),
            },
        )
        .await
    else {
        panic!("worker resolved phone quote");
    };
    assert_eq!(phone_resolved.body, "Looks good from phone.");
    assert_eq!(phone_resolved.author.origin, Some(PersonOrigin::Phone));

    // Reopen SQLite store and verify quotes and person_origin persist cleanly.
    both.reopen().await;
    let Ok(Answer::Quote(after_reopen)) = both
        .ask(&worker_caller, &Query::Quote { id: from_q.clone() })
        .await
    else {
        panic!("resolved after reopen");
    };
    assert_eq!(after_reopen, resolved);

    // An unverified edit clears person_origin in both stores and survives reopen.
    assert_eq!(
        both.run(
            &person,
            &Command::Edit {
                conversation: dm.clone(),
                seq: phone_seq,
                body: "Tampered without app/phone proof.".to_string(),
                signed: None,
            },
        )
        .await,
        Ok(Reply::Done)
    );
    assert_eq!(
        both.ask(
            &worker_caller,
            &Query::Quote {
                id: phone_quote.clone(),
            },
        )
        .await,
        Err(Refusal::InvalidQuote("unverified_origin".into()))
    );
    both.reopen().await;
    assert_eq!(
        both.ask(&worker_caller, &Query::Quote { id: phone_quote })
            .await,
        Err(Refusal::InvalidQuote("unverified_origin".into()))
    );

    // Deleting the person's answer invalidates the quote in both stores.
    assert_eq!(
        both.run(
            &person,
            &Command::Delete {
                conversation: dm,
                seq: a_seq,
                signed: None,
            },
        )
        .await,
        Ok(Reply::Done)
    );
    assert_eq!(
        both.ask(&worker_caller, &Query::Quote { id: from_q }).await,
        Err(Refusal::InvalidQuote("deleted".into()))
    );
}
