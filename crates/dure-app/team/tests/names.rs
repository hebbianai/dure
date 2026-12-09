//! No channel is named like another (contract D0, a note of lane C1).

mod support;

use dure_team::conversation::{Conversation, ConversationKind, Visibility, looks_like};
use dure_team::host::{Change, Command, Refusal, Reply};
use dure_team::id::{RelationId, ResourceId, ResourceKind, RoleName};
use dure_team::policy::{Condition, MAX_LIST_PASSED, RelationRow, SetRef, Subject};
use dure_team::resource::{ResourceRef, Scope};
use serde_json::Value;
use support::member::Team;
use support::world::{NOW, World, conversation};

fn pairs(which: &str) -> Vec<(String, String, String)> {
    let file: Value =
        serde_json::from_str(include_str!("../testdata/names-v1.json")).expect("a document");
    let text = |value: &Value| value.as_str().expect("text").to_string();
    let list = file[which].as_array().expect("a list");
    list.iter()
        .map(|pair| (text(&pair[0]), text(&pair[1]), text(&pair[2])))
        .collect()
}

#[test]
fn names_that_look_the_same_have_one_look() {
    for (one, other, why) in pairs("alike") {
        assert_ne!(one, other, "{why}");
        assert_eq!(looks_like(&one), looks_like(&other), "{why}");
    }
    for (one, other, why) in pairs("apart") {
        assert_ne!(looks_like(&one), looks_like(&other), "{why}");
    }
}

/// Whoever makes a channel named like one that is there is told the name is
/// taken. One that only resembles it in what a reader sees is made.
#[test]
fn a_channel_is_not_named_like_another() {
    let mut world = World::harbor();
    world.without_hurry();
    let create = |world: &mut World, name: &str| {
        let command = Command::CreateChannel {
            name: name.to_string(),
            visibility: Visibility::Open,
            client_id: world.client_id(),
        };
        world.run("prn-mina", command)
    };
    for (one, other, why) in pairs("alike") {
        let made = create(&mut world, &one);
        assert!(
            matches!(made, Ok(Reply::Conversation { .. })),
            "{why}: {made:?}"
        );
        assert_eq!(create(&mut world, &other), Err(Refusal::NameTaken), "{why}");
    }
    // Each pair in an organization of its own: some names are in two pairs.
    for (one, other, why) in pairs("apart") {
        let mut world = World::harbor();
        for name in [one, other] {
            let made = create(&mut world, &name);
            assert!(
                matches!(made, Ok(Reply::Conversation { .. })),
                "{why}: {made:?}"
            );
        }
    }
}

fn create(team: &mut Team, by: &str, name: &str, visibility: Visibility) -> Result<Reply, Refusal> {
    let command = Command::CreateChannel {
        name: name.to_string(),
        visibility,
        client_id: team.client_id(),
    };
    team.run(by, &command)
}

fn made(created: Result<Reply, Refusal>) -> ResourceId {
    match created {
        Ok(Reply::Conversation { id }) => id,
        other => panic!("a channel is made: {other:?}"),
    }
}

/// A name is one channel's only among what someone may read (D0 11). Who is
/// told a name is taken sees the channel that has it, so nobody learns of a
/// private channel by its name.
#[test]
fn a_name_is_taken_only_among_what_someone_sees() {
    let mut team = Team::founded("mina");
    for name in ["theo", "zoe", "ada"] {
        team.add(name, "organization.member");
    }
    let open = Visibility::Open;
    let private = Visibility::Private;
    let theos = made(create(&mut team, "theo", "plans", private));
    // Zoe sees no channel of that name.
    made(create(&mut team, "zoe", "plans", private));
    let taken = Err(Refusal::NameTaken);
    assert_eq!(create(&mut team, "zoe", "pl\u{430}ns", open), taken);
    // Nor does Ada, who makes it open for everyone.
    made(create(&mut team, "ada", "plans", open));
    assert_eq!(create(&mut team, "theo", "pl\u{430}ns", private), taken);
    assert_eq!(create(&mut team, "zoe", "plans", private), taken);
    // Zoe is put in Theo's, beside two of that name she sees already.
    let add = Command::AddMember {
        conversation: theos,
        person: team.id("zoe"),
    };
    assert_eq!(team.run("theo", &add), Ok(Reply::Done));
}

/// A channel someone holds a row on that lets them read it no more, such as one
/// that ran out, is not one they see: its name is free for them.
#[test]
fn a_channel_someone_reads_no_more_leaves_its_name_free() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    let organization = team.host.organization().clone();
    let id = "old-plans";
    let channel = Conversation {
        id: conversation(id),
        kind: ConversationKind::Channel,
        visibility: Visibility::Private,
        name: Some("plans".to_string()),
        parties: None,
        last_seq: 0,
        purged_through: 0,
    };
    let ran_out = RelationRow {
        id: RelationId::new("r-old-plans-theo").expect("an id"),
        subject: Subject::Principal {
            id: team.id("theo"),
        },
        role: RoleName::new("conversation.member").expect("a role"),
        object: ResourceRef::new(
            Scope::Organization(organization),
            ResourceKind::new("conversation").expect("a kind"),
            conversation(id),
        ),
        condition: Condition {
            expires_at_ms: Some(NOW - 1),
            ..Condition::default()
        },
    };
    team.host.apply(vec![
        Change::PutConversation(channel),
        Change::AddRelation(ran_out),
    ]);
    made(create(&mut team, "theo", "plans", Visibility::Private));
}

/// Channels someone may not read change nothing they are told, however many
/// look like a name and wherever they come in the order of ids. Each carries
/// the row by which the organization's owners moderate it, as every channel
/// does, which lets none of them read it.
#[test]
fn channels_kept_from_someone_change_nothing_they_are_told() {
    let mut team = Team::founded("mina");
    team.add("theo", "organization.member");
    let organization = team.host.organization().clone();
    let in_harbor = |kind: &str, id: &str| {
        let kind = ResourceKind::new(kind).expect("a kind");
        let id = ResourceId::new(id).expect("an id");
        ResourceRef::new(Scope::Organization(organization.clone()), kind, id)
    };
    let owners = SetRef {
        object: in_harbor("organization", organization.as_str()),
        role: RoleName::new("organization.owner").expect("a role"),
    };
    let hidden = |prefix: &str, name: &str| {
        let hidden = (0..=MAX_LIST_PASSED).flat_map(|at| {
            let id = format!("{prefix}-{at:04}");
            let moderated = RelationRow {
                id: RelationId::new(format!("r-{id}")).expect("an id"),
                subject: Subject::Set(owners.clone()),
                role: RoleName::new("conversation.moderator").expect("a role"),
                object: in_harbor("conversation", &id),
                condition: Condition::default(),
            };
            let channel = Conversation {
                id: conversation(&id),
                kind: ConversationKind::Channel,
                visibility: Visibility::Private,
                name: Some(name.to_string()),
                parties: None,
                last_seq: 0,
                purged_through: 0,
            };
            [
                Change::PutConversation(channel),
                Change::AddRelation(moderated),
            ]
        });
        hidden.collect::<Vec<_>>()
    };
    // Before it in the order of ids, and in no one's sight.
    team.host.apply(hidden("aaa", "general"));
    team.channel("mina", "general", Visibility::Open);
    let like = create(&mut team, "theo", "generaI", Visibility::Open);
    assert_eq!(like, Err(Refusal::NameTaken));

    let theos = made(create(&mut team, "theo", "plans", Visibility::Private));
    // Nor is Theo's told of to the owner.
    let minas = made(create(&mut team, "mina", "plans", Visibility::Private));
    // Ids that come before any the host gives.
    team.host.apply(hidden("0000", "plans"));
    assert!(conversation("0000-1000") < theos.min(minas));
    for name in ["theo", "mina"] {
        let again = create(&mut team, name, "pl\u{430}ns", Visibility::Private);
        assert_eq!(again, Err(Refusal::NameTaken), "{name}");
    }
}
