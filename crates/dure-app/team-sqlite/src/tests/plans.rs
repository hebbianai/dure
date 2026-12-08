use dure_team::host::Change;

use super::support::{harbor, person_row, principal, resource, stored};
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
            let plans: Vec<_> = ALL.iter().map(plan).collect();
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
/// all, however many conversations others have. A plan does not show this:
/// a search of an index can still pass over all of it.
#[tokio::test]
async fn listing_conversations_costs_the_same_however_many_others_have() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let theirs = |from: usize, to: usize| {
        (from..to)
            .flat_map(|number| ["prn-mina", "prn-zoe"].map(|person| (number, person)))
            .map(|(number, person)| {
                let on = resource("conversation", &format!("cnv-{number:06}"));
                let id = format!("r-{number}-{person}");
                Change::AddRelation(person_row(&id, person, "conversation.member", on))
            })
            .collect()
    };
    let work = || {
        store.with(|harbor| {
            let theo = principal("prn-theo");
            let values = rusqlite::params![theo.as_str(), "conversation", "", 50];
            let work = sql::CANDIDATE_OBJECTS.work(&harbor.connection, values);
            work.expect("listed")
        })
    };
    stored(&store, theirs(0, 10)).await.expect("stored");
    let few = work().await;
    stored(&store, theirs(10, 2_000)).await.expect("stored");
    assert_eq!(work().await, few);
    assert!(few > 0);
}
