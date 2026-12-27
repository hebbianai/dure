use dure_team::conversation::{Conversation, ConversationKind, Visibility};
use dure_team::host::{Answer, Change, Command, Happened, Query, Reply, Served, answer};
use dure_team::id::{DeviceId, KeystoreClass, PrincipalId, ResourceId};
use dure_team::principal::Standing;

use super::support::{
    HARBOR, NOW, caller, channel, harbor, person_row, principal, reading_roles, resource, set_row,
    stored,
};
use crate::row;
use crate::statement::{self as sql, ALL, meter};
use crate::store::TeamStore;

#[tokio::test]
async fn the_latest_reply_walks_the_existing_conversation_sequence_index() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let steps = store
        .with(|harbor| sql::LAST_MESSAGE_BY.plan(&harbor.connection))
        .await
        .unwrap();
    assert!(
        steps.iter().any(|step| step
            .contains("SEARCH message USING INDEX sqlite_autoindex_message_2 (conversation=?)")),
        "{steps:?}"
    );
    assert!(
        !steps
            .iter()
            .any(|step| step.contains("SCAN") || step.contains("TEMP B-TREE")),
        "{steps:?}"
    );
}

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
            let every = ALL
                .iter()
                .chain(crate::member::statement::ALL)
                .chain(crate::agent::statement::ALL)
                .chain(crate::home::statement::ALL);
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
            // `open_ask` holds only the questions still open, at most 20 a
            // conversation: the ones that wait with a time are read from all
            // of it, as no store step is worth an index there (#2843).
            let open_asks = matches!(*name, "DUE_ASKS" | "NEXT_DUE")
                && (step.starts_with("SCAN open_ask") || step == "USE TEMP B-TREE FOR ORDER BY");
            assert!(
                open_asks || (!whole_table && !sorted && !made_up),
                "{name}: {steps:#?}"
            );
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

/// Puts on record people who were removed, numbered from `from` to `to`,
/// straight into the table: their rows stay where they were.
async fn removed(store: &TeamStore, from: usize, to: usize) {
    store
        .with(move |harbor| {
            let put = "INSERT INTO principal (id, kind, standing, owner, expires_at_ms)
                       VALUES (?1, 'person', ?2, NULL, NULL)";
            let standing = row::name(&Standing::Removed).expect("a name");
            for number in from..to {
                let values = rusqlite::params![format!("prn-x{number:04}"), standing];
                harbor.connection.execute(put, values).expect("someone");
            }
        })
        .await;
}

/// Puts devices in use for `person`, numbered from `from` to `to`, straight
/// into the table: what no change writes.
async fn in_use(store: &TeamStore, person: &'static str, from: usize, to: usize) {
    store
        .with(move |harbor| {
            let put = "INSERT INTO device (id, principal, standing, expires_at_ms, keystore)
                       VALUES (?1, ?2, ?3, NULL, ?4)";
            let standing = row::name(&Standing::Active).expect("a name");
            for number in from..to {
                let id = format!("dev-{person}-{number:03}");
                let values = rusqlite::params![id, person, standing, KeystoreClass::OS_BOUND];
                harbor.connection.execute(put, values).expect("a device");
            }
        })
        .await;
}

/// A page of who is in a channel costs what that channel holds and what is
/// asked of the fifty it looks at, and nothing besides. It costs the same with
/// 2,000 private channels kept from the reader that share its members, with
/// five times as many rows behind the page, and however many devices someone
/// it passes over has in use: a question about someone is asked on none of
/// their devices and then on at most eight ([`Host::may`]).
#[tokio::test]
async fn a_page_of_members_costs_the_same_whatever_else_there_is() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let mut private = channel("plans");
    if let Command::CreateChannel { visibility, .. } = &mut private {
        *visibility = Visibility::Private;
    }
    let made = store.run(caller("prn-mina", NOW), private).await;
    let Ok(Reply::Conversation { id }) = made.expect("served") else {
        panic!("a channel");
    };
    let on = resource("conversation", id.as_str());
    // Theo and Zoe are in, and Theo's bot is seated. Rex was, and was
    // removed. Eve's row holds on a device that is not hers, so she reads
    // nowhere, and is asked about on each device of hers in use.
    let mut eve = person_row("r-eve", "prn-eve", "conversation.member", on.clone());
    eve.condition.devices = Some(vec![DeviceId::new("dev-mina").expect("a device id")]);
    let mut rows = vec![
        person_row("r-theo", "prn-theo", "conversation.member", on.clone()),
        person_row("r-zoe", "prn-zoe", "conversation.member", on.clone()),
        person_row("r-rex", "prn-rex", "conversation.member", on.clone()),
        person_row("r-bot", "prn-bot", "agent.seat", on.clone()),
        eve,
    ];
    // Rows of people who were removed, after everyone's but Zoe's.
    let gone = |from: usize, to: usize| {
        let on = on.clone();
        (from..to).map(move |number| {
            let who = format!("prn-x{number:04}");
            person_row(&format!("r-{who}"), &who, "conversation.member", on.clone())
        })
    };
    rows.extend(gone(0, 60));
    removed(&store, 0, 300).await;
    stored(&store, rows.into_iter().map(Change::AddRelation).collect())
        .await
        .expect("stored");
    // Eight in use, as many as a question about her is asked on: one more
    // asked would cost more below.
    in_use(&store, "prn-eve", 0, 7).await;

    let work = || {
        let query = Query::ChannelMembers {
            conversation: id.clone(),
            after: None,
            limit: 50,
        };
        store.serve(move |host, _| Served {
            answer: Ok(meter::steps(|| {
                answer(host, &caller("prn-theo", NOW), &query)
            })),
            changes: Vec::new(),
            effects: Vec::new(),
        })
    };
    let measured = |served: Result<Result<_, _>, _>| served.expect("served").expect("measured");
    let (answered, steps) = measured(work().await);
    let Ok(Answer::ChannelMembers(page)) = &answered else {
        panic!("a page of members: {answered:?}");
    };
    let listed: Vec<&PrincipalId> = page
        .members
        .iter()
        .map(|member| &member.principal)
        .collect();
    let (bot, mina, theo) = (
        principal("prn-bot"),
        principal("prn-mina"),
        principal("prn-theo"),
    );
    assert_eq!(listed, [&bot, &mina, &theo]);
    assert_eq!(page.next, Some(principal("prn-x0044")));
    let first = (answered.clone(), steps);

    // Private channels Theo is not in, with everyone else on the page in them.
    let kept = (0..2_000).flat_map(|number| {
        let id = format!("cnv-kept-{number:05}");
        let elsewhere = resource("conversation", &id);
        let channel = Change::PutConversation(Conversation {
            id: ResourceId::new(id.clone()).expect("an id"),
            kind: ConversationKind::Channel,
            visibility: Visibility::Private,
            name: Some(format!("kept-{number}")),
            parties: None,
            last_seq: 0,
            purged_through: 0,
        });
        let who = [
            "prn-mina",
            "prn-zoe",
            "prn-rex",
            "prn-eve",
            "prn-bot",
            "prn-x0001",
        ];
        let rows = who.map(|person| {
            let row = format!("r-{id}-{person}");
            Change::AddRelation(person_row(
                &row,
                person,
                "conversation.member",
                elsewhere.clone(),
            ))
        });
        let owners = format!("r-{id}-owners");
        let owners = set_row(
            &owners,
            "organization.owner",
            "conversation.moderator",
            elsewhere,
        );
        std::iter::once(channel)
            .chain(rows)
            .chain([Change::AddRelation(owners)])
    });
    stored(&store, kept.collect()).await.expect("stored");
    assert_eq!(
        measured(work().await),
        first,
        "with channels kept from Theo"
    );

    let behind = gone(60, 300).map(Change::AddRelation).collect();
    stored(&store, behind).await.expect("stored");
    assert_eq!(
        measured(work().await),
        first,
        "with more rows behind the page"
    );

    in_use(&store, "prn-eve", 7, 40).await;
    assert_eq!(measured(work().await), first, "with more of Eve's devices");
}
