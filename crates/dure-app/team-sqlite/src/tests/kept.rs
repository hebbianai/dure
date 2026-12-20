//! Step 13 (#2651): what agents say to the person is kept and listed newest
//! first. A file of step 12, of either kind of organization, opens with
//! each conversation knowing when its newest message came, so that what it
//! held before lists as the in-memory host lists it, and a long one opens
//! as fast.

use dure_team::conversation::{ConversationKind, Visibility};
use dure_team::host::{Acting, Answer, Caller, Command, Query, RecentPage, Reply};
use dure_team::id::{AgentRef, ClientId, HomeId, PrincipalId, ResourceId};
use dure_team::policy::{Attested, Context};

use super::support::{Both, NOW, caller, look};

/// What step 13 added, taken away again: a file as step 12 left it.
const STEP_12: &str = "
    DROP TABLE open_ask;
    ALTER TABLE message DROP COLUMN answers;
    ALTER TABLE message DROP COLUMN ask;
    DROP TABLE home_agent_name;
    ALTER TABLE delivery DROP COLUMN reason;
    DROP TABLE upload;
    DROP INDEX conversation_newest;
    ALTER TABLE conversation DROP COLUMN last_at_ms;
    PRAGMA user_version = 12;";

/// The person, through their own backend, at `now_ms`.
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

fn post(conversation: &ResourceId, body: &str) -> Command {
    Command::Post {
        conversation: conversation.clone(),
        thread: None,
        body: body.to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: ClientId::new(format!("c-{body}")).expect("a client id"),
        signed: None,
    }
}

/// Makes the person's agent `name` known and opens their conversation.
async fn own_agent(both: &mut Both, mina: &PrincipalId, name: &str) -> (PrincipalId, ResourceId) {
    let register = Command::RegisterAgent {
        agent: AgentRef::new(name).expect("an agent ref"),
        managers: Vec::new(),
    };
    let Ok(Reply::Agent { principal }) = both.run(&local(mina, NOW), &register).await else {
        panic!("{name} is registered");
    };
    let open = Command::OpenDm {
        with: principal.clone(),
        via: None,
    };
    let Ok(Reply::Conversation { id }) = both.run(&local(mina, NOW), &open).await else {
        panic!("{name}'s conversation opens");
    };
    (principal, id)
}

async fn recent(both: &Both, caller: &Caller) -> RecentPage {
    let read = Query::Recent {
        kinds: vec![ConversationKind::Dm],
        after: None,
        limit: 50,
    };
    match both.ask(caller, &read).await {
        Ok(Answer::Recent(page)) => page,
        other => panic!("the list: {other:?}"),
    }
}

/// A personal workspace of step 12, as v0.2.153 left it: its direct
/// conversations list after the step as they would have, and go on moving
/// to the top as their agents speak.
#[tokio::test]
async fn a_personal_workspace_from_before_lists_its_direct_conversations() {
    let (mut both, mina) = Both::personal().await;
    let (lead, lead_dm) = own_agent(&mut both, &mina, "lead").await;
    let (docs, docs_dm) = own_agent(&mut both, &mina, "docs").await;
    let create = Command::CreateChannel {
        name: "notes".to_string(),
        visibility: Visibility::Open,
        client_id: ClientId::new("c-notes").expect("a client id"),
    };
    let Ok(Reply::Conversation { id: notes }) = both.run(&local(&mina, NOW), &create).await else {
        panic!("notes is made");
    };
    let said = [
        (acting(&mina, &lead, NOW + 1), &lead_dm, "lead-one"),
        (acting(&mina, &docs, NOW + 2), &docs_dm, "docs-one"),
        (local(&mina, NOW + 3), &lead_dm, "mina-one"),
        (local(&mina, NOW + 4), &notes, "mina-notes"),
    ];
    for (caller, conversation, body) in said {
        let posted = both.run(&caller, &post(conversation, body)).await;
        assert!(matches!(posted, Ok(Reply::Posted { .. })), "{posted:?}");
    }
    let before = recent(&both, &local(&mina, NOW + 5)).await;
    let listed: Vec<&ResourceId> = before.items.iter().map(|it| &it.conversation).collect();
    assert_eq!(listed, [&lead_dm, &docs_dm]);

    both.reopen_altered(STEP_12).await;
    assert_eq!(recent(&both, &local(&mina, NOW + 5)).await, before);
    let posted = both
        .run(&acting(&mina, &docs, NOW + 6), &post(&docs_dm, "docs-two"))
        .await;
    assert!(matches!(posted, Ok(Reply::Posted { .. })), "{posted:?}");
    let after = recent(&both, &local(&mina, NOW + 7)).await;
    let listed: Vec<&ResourceId> = after.items.iter().map(|it| &it.conversation).collect();
    assert_eq!(listed, [&docs_dm, &lead_dm]);
    let newest = after.items[0].newest.as_ref().expect("its newest");
    assert_eq!((newest.at_ms, newest.text.as_str()), (NOW + 6, "docs-two"));
}

/// A team workspace of step 12 with a direct conversation between two
/// people: it lists after the step as it would have.
#[tokio::test]
async fn a_team_workspace_from_before_lists_its_direct_conversations() {
    let mut both = Both::harbor().await;
    let general = both.general().await;
    both.post("prn-mina", &general, None, "hello").await;
    let mina = caller("prn-mina", NOW);
    let open = Command::OpenDm {
        with: PrincipalId::new("prn-zoe").expect("a principal"),
        via: Some(general.clone()),
    };
    let Ok(Reply::Conversation { id: direct }) = both.run(&mina, &open).await else {
        panic!("a direct conversation opens");
    };
    both.post("prn-mina", &direct, None, "just us").await;
    let before = recent(&both, &mina).await;
    assert_eq!(before.items.len(), 1, "{before:?}");
    assert_eq!(before.items[0].conversation, direct);

    both.reopen_altered(STEP_12).await;
    assert_eq!(recent(&both, &mina).await, before);
}

/// A direct conversation of step 12 that holds many messages opens, its
/// newest message known, without reading through them.
#[tokio::test]
async fn a_long_conversation_from_before_opens_knowing_its_newest_message() {
    let (mut both, mina) = Both::personal().await;
    let (lead, lead_dm) = own_agent(&mut both, &mina, "lead").await;
    let posted = both
        .run(&acting(&mina, &lead, NOW + 1), &post(&lead_dm, "first"))
        .await;
    assert!(
        matches!(posted, Ok(Reply::Posted { seq: 1, .. })),
        "{posted:?}"
    );
    let id = lead_dm.as_str();
    let many = format!(
        "{STEP_12}
        WITH RECURSIVE n(i) AS (SELECT 2 UNION ALL SELECT i + 1 FROM n WHERE i < 20000)
        INSERT INTO message (conversation, seq, id, thread_root, author, on_behalf_of, body,
            mentions, client_id, created_at_ms, edited_at_ms, deleted_at_ms, replies,
            not_delivered, reactions, device, sent_at_ms, signed)
        SELECT m.conversation, n.i, m.id || '-' || n.i, NULL, m.author, m.on_behalf_of,
            'message ' || n.i, m.mentions, m.client_id || '-' || n.i, m.created_at_ms + n.i,
            NULL, NULL, 0, m.not_delivered, m.reactions, m.device, m.sent_at_ms, m.signed
        FROM n, message m WHERE m.conversation = '{id}' AND m.seq = 1;
        UPDATE conversation SET last_seq = 20000 WHERE id = '{id}';"
    );
    let started = std::time::Instant::now();
    both.reopen_altered(&many).await;
    let took = started.elapsed();
    assert!(took < std::time::Duration::from_secs(10), "{took:?}");
    let person = mina.clone();
    let found = look(&both.store, move |facts| {
        facts.direct_newest(&person, None, 10)
    });
    let found = found.await.expect("looked up");
    let [(conversation, at_ms)] = found.as_slice() else {
        panic!("one: {found:?}");
    };
    assert_eq!(conversation.id, lead_dm);
    assert_eq!(conversation.last_seq, 20_000);
    assert_eq!(*at_ms, NOW + 1 + 20_000);
}
