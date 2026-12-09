//! No channel is named like another (contract D0, a note of lane C1).

mod support;

use dure_team::conversation::{Visibility, looks_like};
use dure_team::host::{Command, Refusal, Reply};
use serde_json::Value;
use support::world::World;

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
