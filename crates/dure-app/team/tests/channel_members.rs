//! Who is in a conversation (D0 10, `conversations.members.v1`): answered only
//! to whoever may read it, and telling nobody else anything of it.

mod support;

use dure_team::conversation::{Range, Visibility};
use dure_team::host::{
    Acting, Answer, Caller, ChannelMember, ChannelMembersPage, Command, MAX_PAGE_ITEMS, Query,
    Refusal, Reply,
};
use dure_team::id::{PrincipalId, RoleName};
use dure_team::principal::OrganizationKind;
use serde_json::json;
use support::member::Team;
use support::world::{
    HARBOR, World, caller, caller_at, conversation, member_row, organization, principal,
};

fn members_of(id: &str, after: Option<PrincipalId>, limit: usize) -> Query {
    Query::ChannelMembers {
        conversation: conversation(id),
        after,
        limit,
    }
}

fn page(answer: Result<Answer, Refusal>) -> ChannelMembersPage {
    match answer {
        Ok(Answer::ChannelMembers(page)) => page,
        other => panic!("a page of members: {other:?}"),
    }
}

fn roles(names: &[&str]) -> Vec<RoleName> {
    names
        .iter()
        .map(|name| RoleName::new(*name).expect("a role"))
        .collect()
}

fn member(principal: PrincipalId, names: &[&str]) -> ChannelMember {
    ChannelMember {
        principal,
        roles: roles(names),
    }
}

/// Mina owns Harbor, where Theo and Sam are members and Vera only views it.
/// Mina's #plans is private, with Theo in it; her #general is open, and Theo
/// joined it.
fn harbor() -> Team {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    team.add("sam", "organization.member");
    team.add("vera", "organization.viewer");
    team.channel("mina", "plans", Visibility::Private);
    team.channel("mina", "general", Visibility::Open);
    let theo = team.id("theo");
    let add = Command::AddMember {
        conversation: conversation("plans"),
        person: theo,
    };
    assert_eq!(team.run("mina", &add), Ok(Reply::Done));
    let join = Command::Join {
        conversation: conversation("general"),
    };
    assert_eq!(team.run("theo", &join), Ok(Reply::Done));
    team
}

/// In principal id order, as the host lists them.
fn sorted(mut members: Vec<ChannelMember>) -> Vec<ChannelMember> {
    members.sort_by(|one, other| one.principal.cmp(&other.principal));
    members
}

fn written(refusal: &Result<Answer, Refusal>) -> Vec<u8> {
    match refusal {
        Err(refusal) => serde_json::to_vec(refusal).expect("written"),
        Ok(answer) => panic!("refused: {answer:?}"),
    }
}

#[test]
fn a_private_channel_answers_its_members() {
    let team = harbor();
    let both = sorted(vec![
        member(team.id("mina"), &["conversation.member"]),
        member(team.id("theo"), &["conversation.member"]),
    ]);
    for name in ["mina", "theo"] {
        let answered = page(team.ask(name, &members_of("plans", None, 50)));
        assert_eq!(answered.members, both, "{name}");
        assert_eq!(answered.next, None, "{name}");
    }
}

/// Whoever may not read a conversation is told the same, byte for byte, as of
/// one that does not exist, and as a timeline of that one would tell them.
#[test]
fn a_conversation_kept_from_someone_is_one_that_does_not_exist() {
    let mut team = harbor();
    let via = conversation("general");
    let dm = Command::OpenDm {
        with: team.id("theo"),
        via: Some(via),
    };
    let Ok(Reply::Conversation { id: dm }) = team.run("mina", &dm) else {
        panic!("a direct conversation");
    };
    let nowhere = team.ask("sam", &members_of("nowhere", None, 50));
    let timeline = Query::Timeline {
        conversation: conversation("nowhere"),
        range: Range::Latest,
        limit: 50,
    };
    let missing = written(&team.ask("sam", &timeline));
    assert_eq!(written(&nowhere), missing);
    let private = team.ask("sam", &members_of("plans", None, 50));
    assert_eq!(written(&private), missing, "{private:?}");
    let of_dm = Query::ChannelMembers {
        conversation: dm.clone(),
        after: None,
        limit: 50,
    };
    assert_eq!(written(&team.ask("sam", &of_dm)), missing);
    // Its two parties are answered.
    let parties = sorted(vec![
        member(team.id("mina"), &["conversation.member"]),
        member(team.id("theo"), &["conversation.member"]),
    ]);
    for name in ["mina", "theo"] {
        assert_eq!(page(team.ask(name, &of_dm)).members, parties, "{name}");
    }
}

/// An open channel is read by everyone in the organization, and its members
/// are those who joined it or were added: its grant to the organization lists
/// nobody.
#[test]
fn an_open_channel_lists_who_joined_and_not_everyone_who_reads_it() {
    let mut team = harbor();
    let vera = team.id("vera");
    let add = Command::AddMember {
        conversation: conversation("general"),
        person: vera,
    };
    assert_eq!(team.run("theo", &add), Ok(Reply::Done));
    let expected = sorted(vec![
        member(team.id("mina"), &["conversation.member"]),
        member(team.id("theo"), &["conversation.member"]),
        // Who only views the organization only reads there.
        member(team.id("vera"), &["conversation.viewer"]),
    ]);
    for name in ["sam", "vera", "mina"] {
        let answered = page(team.ask(name, &members_of("general", None, 50)));
        assert_eq!(answered.members, expected, "{name}");
    }
}

/// Someone who left a channel, or the organization, is not listed, though a
/// removal leaves their rows on the channels they were in.
#[test]
fn whoever_left_is_not_listed() {
    let mut team = harbor();
    let join = Command::Join {
        conversation: conversation("general"),
    };
    assert_eq!(team.run("sam", &join), Ok(Reply::Done));
    let listed = |team: &Team| {
        let answered = page(team.ask("mina", &members_of("general", None, 50)));
        answered
            .members
            .into_iter()
            .map(|member| member.principal)
            .collect::<Vec<_>>()
    };
    let (mina, theo, sam) = (team.id("mina"), team.id("theo"), team.id("sam"));
    let mut everyone = vec![mina.clone(), theo.clone(), sam.clone()];
    everyone.sort();
    assert_eq!(listed(&team), everyone);

    let leave = Command::Leave {
        conversation: conversation("general"),
    };
    assert_eq!(team.run("sam", &leave), Ok(Reply::Done));
    everyone.retain(|principal| principal != &sam);
    assert_eq!(listed(&team), everyone);

    team.remove("mina", "theo");
    assert_eq!(listed(&team), vec![mina]);
    assert!(matches!(
        team.ask("theo", &members_of("general", None, 50)),
        Err(Refusal::Revoked { .. })
    ));
}

/// An agent seated in a private channel reads who is in it, itself among
/// them. An agent of someone in the channel, not seated there itself, is told
/// what anyone kept out is.
#[test]
fn a_seated_agent_sees_who_is_in_and_an_agent_that_is_not_does_not() {
    let mut world = World::harbor();
    world.channel("prn-theo", "plans", Visibility::Private);
    world
        .host
        .policy_facts()
        .add_row(member_row("r-plans-mina", "prn-mina", "plans"));
    let bot = world.register("prn-theo", "bot", None);
    assert_eq!(world.seat("prn-theo", "plans", &bot), Ok(Reply::Done));
    let helper = world.register("prn-mina", "helper", None);
    let as_agent = |owner: &str, backend: &str, agent: &PrincipalId| Caller {
        acting: Some(Acting {
            agent: agent.clone(),
            for_delivery: None,
        }),
        ..caller_at(owner, backend)
    };
    let ask = |caller: &Caller, id: &str| {
        world
            .host
            .ask(&world.policy, caller, &members_of(id, None, 50))
    };

    let seated = page(ask(&as_agent("prn-theo", "home-theo", &bot), "plans"));
    let expected = sorted(vec![
        member(principal("prn-mina"), &["conversation.member"]),
        member(principal("prn-theo"), &["conversation.member"]),
        member(bot.clone(), &["agent.seat"]),
    ]);
    assert_eq!(seated.members, expected);

    let missing = written(&ask(&as_agent("prn-mina", "home-mina", &helper), "nowhere"));
    let unseated = ask(&as_agent("prn-mina", "home-mina", &helper), "plans");
    assert_eq!(written(&unseated), missing, "{unseated:?}");
    // Mina herself, whose agent it is, reads it.
    assert_eq!(page(ask(&caller("prn-mina"), "plans")).members, expected);
}

/// A page holds at most fifty, whatever limit is asked, and goes on from its
/// `next`; someone with a row who may no longer read is passed over.
#[test]
fn pages_hold_fifty_and_go_on_from_next() {
    let names: Vec<String> = (0..120).map(|n| format!("prn-p{n:03}")).collect();
    let mut people: Vec<(&str, &[&str])> =
        vec![("prn-mina", &["organization.owner", "organization.member"])];
    people.extend(
        names
            .iter()
            .map(|name| (name.as_str(), &["organization.member"][..])),
    );
    let mut host = organization(HARBOR, OrganizationKind::Team, &people);
    let mut world = World::harbor();
    std::mem::swap(&mut world.host, &mut host);
    world.channel("prn-mina", "crowd", Visibility::Private);
    for name in &names {
        world
            .host
            .policy_facts()
            .add_row(member_row(&format!("r-{name}"), name, "crowd"));
    }
    // Someone with a row there who is nobody in Harbor reads nothing.
    world
        .host
        .policy_facts()
        .add_row(member_row("r-ghost", "prn-p050x", "crowd"));

    let mut listed = Vec::new();
    let mut after = None;
    let mut pages = 0;
    // 122 rows, fifty looked at a page: a list that goes on longer never
    // moves on from its cursor.
    while pages < 10 {
        let answered = page(world.ask("prn-mina", members_of("crowd", after.clone(), 1_000)));
        assert!(answered.members.len() <= MAX_PAGE_ITEMS);
        listed.extend(answered.members.into_iter().map(|member| member.principal));
        pages += 1;
        after = answered.next;
        if after.is_none() {
            break;
        }
    }
    let mut expected: Vec<PrincipalId> = names.iter().map(|name| principal(name)).collect();
    expected.push(principal("prn-mina"));
    expected.sort();
    assert_eq!(listed, expected);
    assert_eq!(pages, 3);
}

/// The query and its answer are written as D0 10 has them.
#[test]
fn the_query_is_written_as_d0_says() {
    let query = members_of("plans", Some(principal("prn-theo")), 50);
    let written = serde_json::to_value(&query).expect("written");
    assert_eq!(
        written,
        json!({"read": "channel_members", "conversation": "plans", "after": "prn-theo", "limit": 50})
    );
    let first = serde_json::to_value(members_of("plans", None, 50)).expect("written");
    assert_eq!(
        first,
        json!({"read": "channel_members", "conversation": "plans", "limit": 50})
    );
    let answer = Answer::ChannelMembers(ChannelMembersPage {
        members: vec![member(principal("prn-mina"), &["conversation.member"])],
        next: Some(principal("prn-mina")),
    });
    assert_eq!(
        serde_json::to_value(&answer).expect("written"),
        json!({"answer": "channel_members", "with": {
            "members": [{"principal": "prn-mina", "roles": ["conversation.member"]}],
            "next": "prn-mina",
        }})
    );
    assert_eq!(query.requires(), Some("conversations.members.v1"));
}
