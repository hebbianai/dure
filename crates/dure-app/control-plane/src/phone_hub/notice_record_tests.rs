use super::*;

fn id(n: usize) -> String {
    opaque(&n)
}

#[tokio::test]
async fn ids_are_kept_until_their_time_and_the_first_run_for_good() {
    let home = tempfile::tempdir().unwrap();
    let record = NoticeRecord::new(home.path());
    assert_eq!(record.answers_since(5).await, 5);
    let mut open = record.open(5).await;
    open.insert(id(1), 10);
    assert!(open.save().await);

    let record = NoticeRecord::new(home.path());
    assert_eq!(record.answers_since(9).await, 5);
    assert!(record.open(9).await.contains_key(&id(1)));
    assert!(!record.open(10).await.contains_key(&id(1)));
    assert_eq!(record.answers_since(1_000).await, 5);
}

#[tokio::test]
async fn a_full_record_drops_the_ids_that_end_first_and_never_the_first_run() {
    let home = tempfile::tempdir().unwrap();
    let record = NoticeRecord::new(home.path());
    record.answers_since(1).await;
    let mut open = record.open(1).await;
    for n in 0..MAX_IDS {
        open.insert(id(n), 100 + n as i64);
    }
    assert!(open.save().await);
    let record = NoticeRecord::new(home.path());
    let open = record.open(1).await;
    assert_eq!(open.len(), MAX_IDS);
    assert!(!open.contains_key(&id(0)) && open.contains_key(&id(1)));
    drop(open);
    assert_eq!(record.answers_since(2).await, 1);
}

#[tokio::test]
async fn a_prompt_is_known_by_its_words_in_its_own_session() {
    let home = tempfile::tempdir().unwrap();
    let record = NoticeRecord::new(home.path());
    record
        .open(1)
        .await
        .insert(typed_id("s", "Run  it\n\nnow "), 10);
    assert!(record.dure_typed("s", "Run it\r\nnow", 2).await);
    assert!(!record.dure_typed("other", "Run it now", 2).await);
    assert!(!record.dure_typed("s", "Run it later", 2).await);
}

#[tokio::test]
async fn a_full_record_keeps_no_new_id_and_leaves_the_limits_theirs() {
    let home = tempfile::tempdir().unwrap();
    let limits = NoticeRecord::limits(home.path());
    let mut open = limits.open(1).await;
    open.insert(id(0), 5);
    assert!(open.save().await);
    let answers = NoticeRecord::new(home.path());
    for n in 1..MAX_IDS {
        answers.open(1).await.insert(id(n), 100);
    }
    assert!(answers.open(1).await.keep(id(MAX_IDS), 10).await);
    assert!(!answers.open(1).await.keep(id(MAX_IDS), 10).await);
    assert!(!answers.open(1).await.keep(id(MAX_IDS + 1), 1_000).await);
    // There is room again once one ends.
    assert!(answers.open(10).await.keep(id(MAX_IDS + 1), 1_000).await);

    let answers = NoticeRecord::new(home.path());
    assert!(answers.open(10).await.contains_key(&id(1)));
    let limits = NoticeRecord::limits(home.path());
    assert!(limits.open(1).await.contains_key(&id(0)));
}
