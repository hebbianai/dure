use super::support::harbor;
use crate::statement::plans;

/// Every statement finds its rows by an index and gets them in order from
/// it. One that read a whole table, or sorted what it read, would cost more
/// with every message ever sent.
#[tokio::test]
async fn no_statement_reads_a_whole_table_or_sorts() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let plans = store
        .with(|harbor| plans(&harbor.connection).expect("each statement is planned"))
        .await;
    assert!(!plans.is_empty());
    let mut searched = 0;
    for (name, steps) in plans {
        for step in &steps {
            // A subquery's few rows are counted from where it put them.
            let whole_table = step.starts_with("SCAN") && !step.starts_with("SCAN (subquery");
            let sorted = step.contains("TEMP B-TREE");
            let made_up = step.contains("AUTOMATIC");
            assert!(!whole_table && !sorted && !made_up, "{name}: {steps:#?}");
            searched += usize::from(step.starts_with("SEARCH"));
        }
    }
    assert!(searched > 0, "the plans were read");
}
