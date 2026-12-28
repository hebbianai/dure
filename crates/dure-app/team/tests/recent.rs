//! The list of conversations a reader is in, newest message first (#2651):
//! a row says what the conversation is and who else is in it, so that it
//! reads the same with one other party or, later, with many. In a personal
//! workspace, making one's own agents known and opening their conversations
//! costs nobody's budget.

mod support;

use dure_team::conversation::{ConversationKind, Visibility, beginning};
use dure_team::host::feature::PERSONAL_FEATURES;
use dure_team::host::{
    Acting, Answer, Caller, Command, Query, RecentCursor, RecentPage, Refusal, Reply,
};
use dure_team::id::{ClientId, PrincipalId, PrincipalKind, ResourceId};
use dure_team::memory::MemoryHost;
use dure_team::policy::{Attested, Context, Policy};
use support::world::{NOW, agent, conversation, home, org};

const MINA: &str = "org-mina";

fn founded() -> (Policy, MemoryHost, PrincipalId) {
    let policy = Policy::v1();
    let mut host = MemoryHost::empty(org(MINA)).with_features(PERSONAL_FEATURES);
    let founded = host
        .found_personal(&policy, NOW, "Personal")
        .expect("founded");
    (policy, host, founded.person)
}

/// Mina, through her own backend, at `now_ms`.
fn mina_at(person: &PrincipalId, now_ms: i64) -> Caller {
    Caller {
        principal: person.clone(),
        device: None,
        home: Some(home("home-mina")),
        acting: None,
        context: Context {
            now_ms,
            attested: Attested::No,
        },
    }
}

/// Her backend, speaking for `agent`, at `now_ms`.
fn agent_at(person: &PrincipalId, agent: &PrincipalId, now_ms: i64) -> Caller {
    Caller {
        acting: Some(Acting {
            agent: agent.clone(),
            for_delivery: None,
        }),
        ..mina_at(person, now_ms)
    }
}

fn client(id: &str) -> ClientId {
    ClientId::new(id).expect("a client id")
}

/// Makes her agent `name` known and opens their direct conversation, as her
/// backend does the first time either speaks: the agent and the
/// conversation.
fn own_agent(
    policy: &Policy,
    host: &mut MemoryHost,
    mina: &PrincipalId,
    name: &str,
) -> (PrincipalId, ResourceId) {
    let register = Command::RegisterAgent {
        agent: agent(name),
        managers: Vec::new(),
    };
    let Ok(Reply::Agent { principal }) = host.run(policy, &mina_at(mina, NOW), &register) else {
        panic!("{name} is registered");
    };
    let open = Command::OpenDm {
        with: principal.clone(),
        via: None,
    };
    let id = conversation(&format!("dm-{name}"));
    let opened = host.run_naming(policy, &mina_at(mina, NOW), &open, &id);
    assert_eq!(opened, Ok(Reply::Conversation { id: id.clone() }), "{name}");
    (principal, id)
}

fn say(
    policy: &Policy,
    host: &mut MemoryHost,
    caller: &Caller,
    conversation: &ResourceId,
    body: &str,
) -> u64 {
    let post = Command::Post {
        conversation: conversation.clone(),
        thread: None,
        body: body.to_string(),
        mentions: Vec::new(),
        attachments: Vec::new(),
        client_id: client(&format!("c-{}", caller.context.now_ms)),
        ask: None,
        answers: None,
        replaces: None,
        signed: None,
    };
    match host.run(policy, caller, &post) {
        Ok(Reply::Posted { seq, .. }) => seq,
        other => panic!("posted: {other:?}"),
    }
}

fn recent(
    policy: &Policy,
    host: &MemoryHost,
    caller: &Caller,
    kinds: Vec<ConversationKind>,
    after: Option<RecentCursor>,
    limit: usize,
) -> RecentPage {
    let read = Query::Recent {
        kinds,
        after,
        limit,
    };
    match host.ask(policy, caller, &read) {
        Ok(Answer::Recent(page)) => page,
        other => panic!("the list: {other:?}"),
    }
}

#[test]
fn a_person_can_read_only_their_existing_direct_on_the_authenticated_home() {
    let (policy, mut host, mina) = founded();
    let (lead, dm) = own_agent(&policy, &mut host, &mina, "lead");
    let person = mina_at(&mina, NOW + 3);
    let lookup = |host: &MemoryHost, who: &Caller, id: &str| {
        let query: Query = serde_json::from_value(serde_json::json!({
            "read": "direct_with", "agentId": id,
        }))
        .expect("direct read");
        match host.ask(&policy, who, &query) {
            Ok(Answer::Recent(page)) => page,
            other => panic!("the person's own direct: {other:?}"),
        }
    };
    let none = lookup(&host, &person, "absent");
    assert!(none.items.is_empty() && none.next.is_none());
    assert_eq!(lookup(&host, &person, "lead"), none);
    say(
        &policy,
        &mut host,
        &agent_at(&mina, &lead, NOW + 1),
        &dm,
        "first",
    );
    let (_, newer) = own_agent(&policy, &mut host, &mina, "docs");
    say(
        &policy,
        &mut host,
        &mina_at(&mina, NOW + 2),
        &newer,
        "second",
    );
    let before = recent(
        &policy,
        &host,
        &person,
        vec![ConversationKind::Dm],
        None,
        10,
    );
    let got = lookup(&host, &person, "lead");
    assert_eq!(got.items, before.items[1..]);
    assert!(got.next.is_none());
    let mut other = person.clone();
    other.home = Some(home("other"));
    assert_eq!(lookup(&host, &other, "lead"), none);
    other.home = None;
    assert_eq!(lookup(&host, &other, "lead"), none);
    assert_eq!(
        lookup(&host, &agent_at(&mina, &lead, NOW + 3), "lead"),
        none
    );
    assert_eq!(
        recent(
            &policy,
            &host,
            &person,
            vec![ConversationKind::Dm],
            None,
            10
        ),
        before
    );
}

#[test]
fn the_list_shows_each_direct_conversation_by_its_newest_message_and_who_is_in_it() {
    let (policy, mut host, mina) = founded();
    let (lead, lead_dm) = own_agent(&policy, &mut host, &mina, "lead");
    let (docs, docs_dm) = own_agent(&policy, &mut host, &mina, "docs");
    // Opened, and nothing said there: not listed.
    own_agent(&policy, &mut host, &mina, "quiet");
    let long = "word ".repeat(400);
    say(
        &policy,
        &mut host,
        &agent_at(&mina, &lead, NOW + 1),
        &lead_dm,
        "first",
    );
    say(
        &policy,
        &mut host,
        &agent_at(&mina, &docs, NOW + 2),
        &docs_dm,
        &long,
    );
    say(
        &policy,
        &mut host,
        &agent_at(&mina, &lead, NOW + 3),
        &lead_dm,
        "second",
    );

    let dm = || vec![ConversationKind::Dm];
    let page = recent(&policy, &host, &mina_at(&mina, NOW + 4), dm(), None, 50);
    assert_eq!(page.organization_id, org(MINA));
    assert_eq!(page.kinds, dm());
    let order: Vec<&ResourceId> = page.items.iter().map(|item| &item.conversation).collect();
    assert_eq!(order, [&lead_dm, &docs_dm]);
    assert_eq!(page.next, None);
    let first = &page.items[0];
    assert_eq!(first.kind, ConversationKind::Dm);
    let [party] = first.with.as_slice() else {
        panic!("one other party: {:?}", first.with);
    };
    assert_eq!(party.principal, lead);
    assert!(party.kind.is(PrincipalKind::AGENT));
    assert_eq!(party.agent_id, Some(agent("lead")));
    assert_eq!(
        (party.name.as_ref(), party.here),
        (None, None),
        "its home's"
    );
    let newest = first.newest.as_ref().expect("its newest message");
    assert_eq!(
        (
            newest.seq,
            newest.at_ms,
            &newest.author,
            newest.text.as_str()
        ),
        (2, NOW + 3, &lead, "second")
    );
    assert_eq!(newest.files, 0);
    assert_eq!((first.unread, first.last_read_seq), (2, 0));
    let cut = &page.items[1].newest.as_ref().unwrap().text;
    assert_eq!(cut, &beginning(&long, 280));
    assert!(cut.chars().count() <= 280);

    // One a page: the next goes on where the page before ended.
    let one = recent(&policy, &host, &mina_at(&mina, NOW + 4), dm(), None, 1);
    assert_eq!(one.items.len(), 1);
    assert_eq!(one.items[0].conversation, lead_dm);
    let next = one.next.clone().expect("more");
    assert_eq!(next.conversation, lead_dm);
    let two = recent(
        &policy,
        &host,
        &mina_at(&mina, NOW + 4),
        dm(),
        Some(next),
        1,
    );
    assert_eq!(two.items[0].conversation, docs_dm);
    assert_eq!(two.next, None);

    // Her read mark counts down what is unread.
    let read = Command::MarkRead {
        conversation: lead_dm.clone(),
        seq: 1,
    };
    host.run(&policy, &mina_at(&mina, NOW + 5), &read)
        .expect("read");
    let page = recent(&policy, &host, &mina_at(&mina, NOW + 5), dm(), None, 50);
    assert_eq!((page.items[0].unread, page.items[0].last_read_seq), (1, 1));

    // An agent reads its own, with her in it.
    let its = recent(
        &policy,
        &host,
        &agent_at(&mina, &lead, NOW + 5),
        dm(),
        None,
        50,
    );
    assert_eq!(its.items.len(), 1);
    assert_eq!(its.items[0].conversation, lead_dm);
    let [her] = its.items[0].with.as_slice() else {
        panic!("one other party: {:?}", its.items[0].with);
    };
    assert_eq!(her.principal, mina);
    assert!(her.kind.is(PrincipalKind::PERSON));
    assert_eq!(her.agent_id, None);

    // Channels are not listed yet, and the answer says which kinds were.
    let channels = recent(
        &policy,
        &host,
        &mina_at(&mina, NOW + 5),
        vec![ConversationKind::Channel],
        None,
        50,
    );
    assert!(channels.items.is_empty());
    assert!(channels.kinds.is_empty());
    let both = vec![ConversationKind::Channel, ConversationKind::Dm];
    let both = recent(&policy, &host, &mina_at(&mina, NOW + 5), both, None, 50);
    assert_eq!(both.kinds, dm());
    assert_eq!(both.items.len(), 2);
}

/// Her backend makes her agents known and opens their conversations as
/// they come, which may be many at once: that costs nobody's budget. What
/// she changes herself still does.
#[test]
fn making_her_own_agents_known_costs_nobody_s_budget() {
    let (policy, mut host, mina) = founded();
    // Two changes each: past the sixty a member makes in ten minutes.
    for index in 0..40 {
        own_agent(&policy, &mut host, &mina, &format!("agent-{index}"));
    }
    let mut made = 0;
    let limited = loop {
        let create = Command::CreateChannel {
            name: format!("room-{made}"),
            visibility: Visibility::Open,
            client_id: client(&format!("c-room-{made}")),
        };
        let id = conversation(&format!("room-{made}"));
        match host.run_naming(&policy, &mina_at(&mina, NOW), &create, &id) {
            Ok(_) => made += 1,
            Err(refusal) => break refusal,
        }
        assert!(made <= 100, "her own changes are counted");
    };
    assert!(matches!(limited, Refusal::Limited { .. }), "{limited:?}");
    assert_eq!(made, 60, "all of her budget was left for her own changes");
}
