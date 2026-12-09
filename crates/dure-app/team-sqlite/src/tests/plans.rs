use dure_team::conversation::{Conversation, ConversationKind, Visibility};
use dure_team::host::{Change, Happened, Reply};
use dure_team::id::ResourceId;

use super::support::{
    HARBOR, NOW, caller, channel, harbor, person_row, reading_roles, resource, set_row, stored,
};
use crate::row;
use crate::statement::{self as sql, ALL};

/// Every statement finds its rows by an index and gets them in order from
/// it. One that read a whole table, or sorted what it read, would cost more
/// with every message ever sent.
#[tokio::test]
async fn no_statement_reads_a_whole_table_or_sorts_and_no_index_is_idle() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let (plans, indexes) = store
        .with(|harbor| {
            let connection = &harbor.connection;
            let plan = |statement: &sql::Statement| {
                let steps = statement.plan(connection).expect("a plan");
                (statement.name(), steps)
            };
            let every = ALL.iter().chain(crate::member::statement::ALL);
            let plans: Vec<_> = every.map(plan).collect();
            // The ones the schema names. The others hold a key.
            let named = "SELECT name FROM sqlite_schema WHERE type = 'index' AND sql IS NOT NULL";
            let mut named = connection.prepare(named).expect("the indexes");
            let names = named.query_map([], |row| row.get(0)).expect("their names");
            let names: Vec<String> = names.map(|name| name.expect("a name")).collect();
            (plans, names)
        })
        .await;
    for (name, steps) in &plans {
        for step in steps {
            // A subquery's few rows are counted from where it put them.
            let whole_table = step.starts_with("SCAN") && !step.starts_with("SCAN (subquery");
            let sorted = step.contains("TEMP B-TREE");
            let made_up = step.contains("AUTOMATIC");
            assert!(!whole_table && !sorted && !made_up, "{name}: {steps:#?}");
        }
    }
    // An index no statement uses costs every write and says that some
    // statement runs otherwise than was meant.
    assert!(!indexes.is_empty());
    for index in indexes {
        let used = |step: &String| step.split(' ').any(|word| word == index);
        assert!(
            plans.iter().any(|(_, steps)| steps.iter().any(used)),
            "{index} is used by no statement"
        );
    }
}

/// Listing someone's conversations costs what is theirs and what is open to
/// a set they are in, however many conversations others have. A plan does
/// not show this: a search of an index can still pass over all of it.
#[tokio::test]
async fn listing_conversations_costs_the_same_however_many_others_have() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    // Each has two members, and lets the organization's owner moderate.
    let of_others = |from: usize, to: usize| {
        (from..to)
            .flat_map(|number| {
                let on = resource("conversation", &format!("cnv-{number:06}"));
                let [mina, zoe] = ["prn-mina", "prn-zoe"].map(|person| {
                    let id = format!("r-{number}-{person}");
                    person_row(&id, person, "conversation.member", on.clone())
                });
                let owner = format!("r-{number}-owner");
                let owner = set_row(&owner, "organization.owner", "conversation.member", on);
                [mina, zoe, owner]
            })
            .map(Change::AddRelation)
            .collect()
    };
    let work = || {
        store.with(|harbor| {
            let connection = &harbor.connection;
            let (theo, kind) = ("prn-theo", "conversation");
            let sets = sql::SETS_OF.work(connection, [theo, kind]);
            let own = sql::OWN_OBJECTS.work(connection, rusqlite::params![theo, kind, "", 50]);
            let open = rusqlite::params![
                "organization",
                HARBOR,
                "organization.member",
                kind,
                "conversation.member",
                "",
                50
            ];
            let open = sql::SET_OBJECTS.work(connection, open);
            [sets, own, open].map(|work| work.expect("listed"))
        })
    };
    stored(&store, of_others(0, 10)).await.expect("stored");
    let few = work().await;
    stored(&store, of_others(10, 2_000)).await.expect("stored");
    assert_eq!(work().await, few);
}

/// Finding the channels that look like a name, among what someone may read,
/// costs what they and their sets hold: the same with private channels others
/// keep from them as without, whatever those are called and wherever their ids
/// come. Each of those has a member and lets the organization's owners
/// moderate, as every channel does.
#[tokio::test]
async fn names_cost_the_same_whatever_others_keep() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let made = store.run(caller("prn-mina", NOW), channel("plans")).await;
    assert!(matches!(
        made.expect("served"),
        Ok(Reply::Conversation { .. })
    ));
    // A look-alike of what is asked, and names that come before and after it,
    // under ids before and after any the host gives.
    let names = ["pl\u{430}ns", "aardvark", "zebra", "\u{ff5a}"];
    let zoes = |from: usize, to: usize| {
        let kept = (from..to).flat_map(|number| {
            let prefix = if number % 2 == 0 { "0" } else { "zz" };
            let id = format!("cnv-{prefix}-{number:06}");
            let on = resource("conversation", &id);
            let channel = Change::PutConversation(Conversation {
                id: ResourceId::new(id).expect("an id"),
                kind: ConversationKind::Channel,
                visibility: Visibility::Private,
                name: Some(names[number % names.len()].to_string()),
                parties: None,
                last_seq: 0,
                purged_through: 0,
            });
            let zoe = person_row(
                &format!("r-{number}-zoe"),
                "prn-zoe",
                "conversation.member",
                on.clone(),
            );
            let owners = format!("r-{number}-owners");
            let owners = set_row(&owners, "organization.owner", "conversation.moderator", on);
            [
                channel,
                Change::AddRelation(zoe),
                Change::AddRelation(owners),
            ]
        });
        kept.collect()
    };
    // What `channels_of` runs for someone, step by step.
    let work = |person: &'static str| {
        store.with(move |harbor| {
            let connection = &harbor.connection;
            let (kind, name) = ("conversation", "plans");
            let own = rusqlite::params![person, kind, name, 50];
            let mut work = vec![
                sql::OWN_CHANNELS_LIKE
                    .work(connection, own)
                    .expect("looked"),
            ];
            work.push(
                sql::SETS_OF
                    .work(connection, [person, kind])
                    .expect("looked"),
            );
            let sets = sql::SETS_OF.many(connection, [person, kind], row::set_of);
            for [of, id, held] in &sets.expect("the sets") {
                for role in reading_roles() {
                    let values = rusqlite::params![of, id, held, kind, role.as_str(), name, 50];
                    work.push(
                        sql::SET_CHANNELS_LIKE
                            .work(connection, values)
                            .expect("looked"),
                    );
                }
            }
            work
        })
    };
    let none = [work("prn-theo").await, work("prn-mina").await];
    stored(&store, zoes(0, 8)).await.expect("stored");
    assert_eq!([work("prn-theo").await, work("prn-mina").await], none);
    stored(&store, zoes(8, 2_000)).await.expect("stored");
    assert_eq!([work("prn-theo").await, work("prn-mina").await], none);
}

/// Each thing that happens drops what is too old. That costs what goes, and not
/// what stays.
#[tokio::test]
async fn dropping_what_is_too_old_costs_the_same_however_much_stays() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let entries = |count: usize| {
        let entry = Change::Log {
            at_ms: NOW,
            happened: Happened::Unknown,
        };
        vec![entry; count]
    };
    let work = || {
        store.with(|harbor| {
            let work = sql::TRIM_LOG.work(&harbor.connection, [NOW, NOW]);
            work.expect("trimmed")
        })
    };
    stored(&store, entries(10)).await.expect("stored");
    let few = work().await;
    stored(&store, entries(2_000)).await.expect("stored");
    assert_eq!(work().await, few);
}
