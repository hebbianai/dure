//! Questions (#2651, #2843) in the file: what a message asks and answers is
//! kept as the in-memory host keeps it, and `open_ask` holds one row for
//! each question that waits, and none for one that no longer does.

use dure_team::ask::{Answers, AskAnswer, AskOption, AskResponse, AskState, Question};
use dure_team::conversation::ConversationKind;
use dure_team::host::{Acting, Answer, AskTo, Caller, Command, MAX_OPEN_ASKS, Query, Reply};
use dure_team::id::{AgentRef, ClientId, HomeId, PrincipalId, ResourceId};
use dure_team::policy::{Attested, Context};

use super::support::{Both, NOW, look};

fn local(person: &PrincipalId, now_ms: i64) -> Caller {
    Caller {
        principal: person.clone(),
        device: None,
        home: Some(HomeId::new("home-mina").expect("a home id")),
        acting: None,
        context: Context {
            now_ms,
            attested: Attested::No,
        },
    }
}

fn acting(person: &PrincipalId, agent: &PrincipalId, now_ms: i64) -> Caller {
    Caller {
        acting: Some(Acting {
            agent: agent.clone(),
            for_delivery: None,
        }),
        ..local(person, now_ms)
    }
}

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
        ..Question::default()
    }
}

fn post(
    conversation: &ResourceId,
    id: &str,
    body: &str,
    ask: Option<Question>,
    answers: Option<Answers>,
) -> Command {
    Command::Post {
        conversation: conversation.clone(),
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

async fn posted(both: &mut Both, caller: &Caller, command: Command) -> u64 {
    match both.run(caller, &command).await {
        Ok(Reply::Posted { seq, .. }) => seq,
        other => panic!("posted: {other:?}"),
    }
}

/// The rows of `open_ask`, as (sequence number, author).
async fn open_rows(both: &Both) -> Vec<(u64, String)> {
    both.store
        .with(|harbor| {
            let rows = "SELECT seq, author FROM open_ask ORDER BY conversation, seq";
            let mut rows = harbor.connection.prepare(rows).expect("the rows");
            let read = rows.query_map([], |row| Ok((row.get::<_, i64>(0)?, row.get(1)?)));
            let read = read.expect("read").map(|row| row.expect("a row"));
            read.map(|(seq, author)| (seq.try_into().expect("a number"), author))
                .collect()
        })
        .await
}

#[tokio::test]
async fn questions_and_answers_are_kept_and_open_ones_listed() {
    let (mut both, mina) = Both::personal().await;
    let register = Command::RegisterAgent {
        agent: AgentRef::new("lead").expect("an agent ref"),
        managers: Vec::new(),
    };
    let Ok(Reply::Agent { principal: lead }) = both.run(&local(&mina, NOW), &register).await else {
        panic!("her agent is registered");
    };
    let open = Command::OpenDm {
        with: lead.clone(),
        via: None,
    };
    let Ok(Reply::Conversation { id: dm }) = both.run(&local(&mina, NOW), &open).await else {
        panic!("their conversation opens");
    };
    let agent = acting(&mina, &lead, NOW + 1);
    let first = posted(
        &mut both,
        &agent,
        post(&dm, "c-1", "Which?", Some(choice()), None),
    )
    .await;
    let second = posted(
        &mut both,
        &agent,
        post(&dm, "c-2", "When now?", Some(choice()), None),
    )
    .await;
    let third = posted(
        &mut both,
        &agent,
        post(&dm, "c-3", "Go on?", Some(Question::default()), None),
    )
    .await;
    let author = lead.as_str().to_string();
    let every = vec![
        (first, author.clone()),
        (second, author.clone()),
        (third, author.clone()),
    ];
    assert_eq!(open_rows(&both).await, every);

    // A choice, a withdrawal and a deletion each take one off.
    let chose = Answers {
        seq: first,
        value: Some(AskAnswer::Select {
            option_ids: vec!["fresh".to_string()],
        }),
    };
    let answer = posted(
        &mut both,
        &local(&mina, NOW + 2),
        post(&dm, "c-4", "", None, Some(chose)),
    )
    .await;
    let withdraw = Command::SetAsk {
        conversation: dm.clone(),
        seq: second,
        to: AskTo::Withdrawn,
    };
    assert_eq!(both.run(&agent, &withdraw).await, Ok(Reply::Done));
    assert_eq!(open_rows(&both).await, vec![(third, author.clone())]);
    let delete = Command::Delete {
        conversation: dm.clone(),
        seq: third,
        signed: None,
    };
    assert_eq!(both.run(&agent, &delete).await, Ok(Reply::Done));
    assert_eq!(open_rows(&both).await, Vec::new());

    // One settled in words opens again, and its row comes back.
    let fourth = posted(
        &mut both,
        &agent,
        post(&dm, "c-5", "Shall I?", Some(choice()), None),
    )
    .await;
    let back = posted(
        &mut both,
        &local(&mina, NOW + 3),
        post(&dm, "c-6", "why?", None, None),
    )
    .await;
    assert_eq!(open_rows(&both).await, Vec::new());
    let reopen = Command::SetAsk {
        conversation: dm.clone(),
        seq: fourth,
        to: AskTo::Open,
    };
    assert_eq!(both.run(&agent, &reopen).await, Ok(Reply::Done));
    assert_eq!(open_rows(&both).await, vec![(fourth, author)]);

    // What the file holds reads back as it was written, after it opens again.
    let read = Query::Timeline {
        conversation: dm.clone(),
        range: dure_team::conversation::Range::Latest,
        limit: 50,
    };
    let before = both.ask(&local(&mina, NOW + 4), &read).await;
    both.reopen().await;
    let after = both.ask(&local(&mina, NOW + 4), &read).await;
    assert_eq!(after, before);
    let Ok(Answer::Messages(page)) = after else {
        panic!("the conversation reads");
    };
    let message = |seq: u64| page.messages.iter().find(|it| it.seq == seq).expect("kept");
    let asked = message(first).ask.clone().expect("it asks");
    assert_eq!(
        (asked.state, asked.settled_by),
        (AskState::Answered, Some(answer))
    );
    assert_eq!(message(answer).body, "Start fresh");
    assert_eq!(message(third).ask, None, "deleted");
    let words = message(back).answers.clone().expect("words answer");
    assert_eq!((words.seq, words.value), (fourth, None));

    let list = Query::Recent {
        kinds: vec![ConversationKind::Dm],
        after: None,
        limit: 10,
    };
    let Ok(Answer::Recent(listed)) = both.ask(&local(&mina, NOW + 5), &list).await else {
        panic!("the list");
    };
    assert_eq!(listed.items[0].asking, 1);
    let open = look(&both.store, move |facts| {
        facts.open_asks(&dm, MAX_OPEN_ASKS)
    })
    .await;
    assert_eq!(open.expect("read"), vec![fourth]);
}
