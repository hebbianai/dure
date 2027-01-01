//! A backend owns one document. An edit takes the write lock before
//! reading it, so two edits from the same revision cannot replace each other.

use dure_app::{DomainStoreErrorV1, WorkLevelChangeV1, WorkLevelEditV1, WorkLevelV1, WorkLevelsV1};
use sqlx::SqliteConnection;

use crate::SqliteDomainStore;
use crate::error::{identity_conflict, map_sqlx, serialization};

pub(crate) const CREATE_WORK_LEVELS: &str = r#"
CREATE TABLE IF NOT EXISTS work_levels (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1),
    document_json TEXT NOT NULL
)
"#;

// Receipt repair drops and rebuilds projections. The choice belongs to the
// immutable first event, as do the workflow effects of a planned start.
pub(crate) const CREATE_START_CHOICES: &str = r#"
CREATE TABLE IF NOT EXISTS agent_spawn_work_levels (
    operation_id TEXT PRIMARY KEY NOT NULL,
    plan_sequence INTEGER NOT NULL CHECK (plan_sequence = 1),
    selection_json TEXT NOT NULL,
    FOREIGN KEY (operation_id, plan_sequence) REFERENCES agent_spawn_events(operation_id, sequence) ON DELETE CASCADE
)
"#;

pub(crate) async fn read_on(
    connection: &mut SqliteConnection,
) -> Result<WorkLevelsV1, DomainStoreErrorV1> {
    let source = sqlx::query_scalar::<_, String>(
        "SELECT document_json FROM work_levels WHERE singleton = 1",
    )
    .fetch_optional(connection)
    .await
    .map_err(|error| map_sqlx("read_work_levels", error))?;
    let Some(source) = source else {
        return Ok(WorkLevelsV1::empty());
    };
    let saved: WorkLevelsV1 =
        serde_json::from_str(&source).map_err(|error| serialization("work levels", error))?;
    if saved.schema_version != 1
        || !["hard", "medium", "easy"]
            .iter()
            .all(|level| saved.level_revisions.contains_key(*level))
        || !saved
            .levels
            .keys()
            .all(|level| saved.level_revisions.contains_key(level))
        || saved
            .level_revisions
            .values()
            .any(|&rev| rev > saved.revision)
    {
        return Err(crate::error::storage(
            "work_levels",
            "invalid document version",
        ));
    }
    Ok(saved)
}

pub(crate) async fn checked_on(
    connection: &mut SqliteConnection,
    preview: Option<(WorkLevelV1, u64)>,
) -> Result<WorkLevelsV1, DomainStoreErrorV1> {
    let saved = read_on(connection).await?;
    if let Some((level, seen)) = preview {
        if saved.level_revisions.get(level.as_str()) != Some(&seen) {
            return Err(identity_conflict(
                "work_levels",
                level.as_str(),
                "work choices changed",
            ));
        }
    }
    Ok(saved)
}

impl SqliteDomainStore {
    pub async fn recorded_work_level(
        &self,
        operation: &dure_app::OperationIdV1,
    ) -> Result<Option<dure_app::WorkLevelStartV1>, DomainStoreErrorV1> {
        let record = sqlx::query_scalar::<_, String>(
            "SELECT selection_json FROM agent_spawn_work_levels WHERE operation_id = ?1",
        )
        .bind(operation.as_str())
        .fetch_optional(&self.pool)
        .await
        .map_err(|e| map_sqlx("read_start_choice", e))?;
        record
            .map(|json| serde_json::from_str(&json).map_err(|e| serialization("start choice", e)))
            .transpose()
    }

    /// A display read or a start without a preview passes None. A preview
    /// belongs to the exact host on which the start is being prepared.
    pub async fn work_levels(
        &self,
        preview: Option<(WorkLevelV1, u64)>,
    ) -> Result<WorkLevelsV1, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_work_levels", error))?;
        checked_on(&mut connection, preview).await
    }

    /// The result includes the current document on a stale edit. No read
    /// ever copies catalog suggestions into the saved choices.
    pub async fn edit_work_level(
        &self,
        edit: &WorkLevelEditV1,
    ) -> Result<dure_app::WorkLevelWriteV1, DomainStoreErrorV1> {
        use dure_app::WorkLevelWriteV1::{Conflict, Saved};
        edit.validate()?;
        let mut tx = self.begin_immediate_with_retry("edit_work_level").await?;
        let mut saved = read_on(&mut tx).await?;
        if saved.revision != edit.expected_revision {
            return Ok(Conflict(saved));
        }
        let key = edit.level.as_str();
        let choices = match &edit.change {
            WorkLevelChangeV1::Set { choices } => Some(choices),
            WorkLevelChangeV1::Reset {} => None,
        };
        if saved.levels.get(key) != choices {
            if saved.revision >= 9_007_199_254_740_991 {
                return Err(crate::error::storage("work_levels", "revision exhausted"));
            }
            saved.revision += 1;
            saved.level_revisions.insert(key.into(), saved.revision);
            match choices {
                Some(entries) => {
                    saved.levels.insert(key.into(), entries.clone());
                }
                None => {
                    saved.levels.remove(key);
                }
            }
            let source = serde_json::to_string(&saved)
                .map_err(|error| serialization("work levels", error))?;
            sqlx::query(
                "INSERT INTO work_levels (singleton, document_json) VALUES (1, ?1)
                 ON CONFLICT(singleton) DO UPDATE SET document_json = excluded.document_json",
            )
            .bind(source)
            .execute(&mut *tx)
            .await
            .map_err(|error| map_sqlx("edit_work_level", error))?;
        }
        tx.commit()
            .await
            .map_err(|error| map_sqlx("edit_work_level", error))?;
        Ok(Saved(saved))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::WorkLevelV1::{Easy, Hard, Medium};
    use dure_app::WorkLevelWriteV1::{Conflict, Saved};
    use serde_json::{Value, json};

    async fn save(store: &SqliteDomainStore, edit: WorkLevelEditV1) -> WorkLevelsV1 {
        let Saved(document) = store.edit_work_level(&edit).await.unwrap() else {
            panic!("unexpected revision conflict")
        };
        document
    }

    fn set(revision: u64, level: WorkLevelV1, choices: Value) -> WorkLevelEditV1 {
        serde_json::from_value(json!({
            "schemaVersion":1, "expectedRevision":revision, "level":level,
            "change":{"kind":"set", "choices":choices}
        }))
        .unwrap()
    }

    fn entry(model: &str) -> Value {
        json!({"providerId":"fixture","model":model,"effort":{"kind":"fixed","value":"high"}})
    }

    #[tokio::test]
    async fn work_levels_never_overwrite_a_document_with_missing_revisions() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        for missing in ["hard", "future"] {
            let mut document = WorkLevelsV1::empty();
            document.levels.insert("future".into(), vec![]);
            document.level_revisions.insert("future".into(), 0);
            document.level_revisions.remove(missing);
            let source = serde_json::to_string(&document).unwrap();
            sqlx::query("INSERT OR REPLACE INTO work_levels VALUES (1, ?1)")
                .bind(&source)
                .execute(&store.pool)
                .await
                .unwrap();
            assert!(store.work_levels(None).await.is_err());
            assert!(
                store
                    .edit_work_level(&set(0, Medium, json!([])))
                    .await
                    .is_err()
            );
            let kept = sqlx::query_scalar::<_, String>("SELECT document_json FROM work_levels")
                .fetch_one(&store.pool)
                .await
                .unwrap();
            assert_eq!(kept, source);
        }
    }

    #[tokio::test]
    async fn work_levels_read_does_not_materialize_suggestions_and_reset_is_not_empty() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        let initial = store.work_levels(None).await.unwrap();
        assert_eq!(initial.revision, 0);
        assert!(initial.levels.is_empty());
        assert_eq!(
            sqlx::query_scalar::<_, i64>("SELECT COUNT(*) FROM work_levels")
                .fetch_one(&store.pool)
                .await
                .unwrap(),
            0
        );
        let saved = save(&store, set(0, Easy, json!([]))).await;
        assert_eq!(saved.levels["easy"].len(), 0);
        assert_eq!(saved.revision, 1);
        assert_eq!(save(&store, set(1, Easy, json!([]))).await, saved);
        let reset = WorkLevelEditV1 {
            schema_version: 1,
            expected_revision: 1,
            level: Easy,
            change: WorkLevelChangeV1::Reset {},
        };
        let restored = save(&store, reset).await;
        assert_eq!(restored.revision, 2);
        assert_eq!(restored.levels, initial.levels);
        drop(store);
        let reopened = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(reopened.work_levels(None).await.unwrap(), restored);
        assert!(reopened.work_levels(Some((Easy, 1))).await.is_err());
    }

    #[tokio::test]
    async fn work_levels_edits_preserve_unknown_neighbors_and_other_modes() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let adaptive = json!([{"providerId":"fixture","model":"daily",
            "effort":{"kind":"auto","low":"medium","high":"high"}}]);
        let mut list = json!([
            entry("old"),
            {"more":{"new":[4]},"providerId":"future-service","model":"gone","effort":{"kind":"fixed","value":"future"}},
            {"providerId":"fixture","model":"next","effort":{"kind":"adaptive","bands":[1,2],"rule":{"a":true}}}
        ]);
        save(&store, set(0, Medium, adaptive.clone())).await;
        save(&store, set(1, Hard, list.clone())).await;
        let mut future = json!(store.work_levels(None).await.unwrap());
        future["extraSetting"] = json!({"later":true});
        future["levelRevisions"]["future"] = json!(1);
        future["levels"]["future"] = json!([entry("next")]);
        sqlx::query("UPDATE work_levels SET document_json = ?1")
            .bind(future.to_string())
            .execute(&store.pool)
            .await
            .unwrap();
        let mut read = store.work_levels(None).await.unwrap();
        assert!(read.levels["hard"][2].effort.known().is_none());
        assert!(read.levels["medium"][0].effort.known().is_some());
        list[0] = entry("new");
        let hard = read.levels.get_mut("hard").unwrap();
        hard[0] = serde_json::from_value(list[0].clone()).unwrap();
        let edit = set(read.revision, Hard, json!(hard));
        let saved = save(&store, edit.clone()).await;
        assert_eq!(
            json!(saved),
            json!({"schemaVersion":1,"revision":3,
            "extraSetting":{"later":true},
            "levelRevisions":{"medium":1,"hard":3,"easy":0,"future":1},
            "levels":{"medium":adaptive,"hard":list,"future":[entry("next")]}})
        );
        assert_eq!(
            store.edit_work_level(&edit).await.unwrap(),
            Conflict(saved.clone())
        );
        assert_eq!(store.work_levels(None).await.unwrap(), saved);
    }

    #[tokio::test]
    async fn work_levels_previews_compare_only_the_requested_level_on_the_target() {
        let root = tempfile::tempdir().unwrap();
        let local = SqliteDomainStore::open(root.path().join("local.sqlite"))
            .await
            .unwrap();
        let remote = SqliteDomainStore::open(root.path().join("remote.sqlite"))
            .await
            .unwrap();
        let first = save(&local, set(0, Hard, json!([entry("local")]))).await;
        let second = save(&remote, set(0, Hard, json!([entry("server")]))).await;
        assert_eq!(first.revision, second.revision);
        assert_ne!(first.levels, second.levels);
        let preview = Some((Hard, second.level_revisions["hard"]));
        save(&remote, set(1, Easy, json!([]))).await;
        assert_eq!(
            remote.work_levels(preview).await.unwrap().levels["hard"],
            second.levels["hard"]
        );
        save(&remote, set(2, Hard, json!([]))).await;
        assert!(remote.work_levels(preview).await.is_err());
        assert!(remote.work_levels(Some((Hard, 4))).await.is_err());
        assert_eq!(local.work_levels(preview).await.unwrap(), first);
    }

    #[tokio::test]
    async fn work_levels_concurrent_edits_return_the_winning_document() {
        let root = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(root.path().join("store.sqlite"))
            .await
            .unwrap();
        let one = set(0, Hard, json!([]));
        let two = set(0, Easy, json!([]));
        let (a, b) = tokio::join!(store.edit_work_level(&one), store.edit_work_level(&two));
        let (winner, stale) = match (a.unwrap(), b.unwrap()) {
            (Saved(a), Conflict(b)) | (Conflict(b), Saved(a)) => (a, b),
            _ => panic!("exactly one edit must win"),
        };
        assert_eq!(winner, stale);
        assert_eq!(winner.revision, 1);
        assert_eq!(winner, store.work_levels(None).await.unwrap());
    }

    #[test]
    fn work_levels_limit_edits_without_losing_unknown_data() {
        assert!(
            set(0, Hard, json!(vec![entry("one"); 64]))
                .validate()
                .is_ok()
        );
        assert!(
            set(0, Hard, json!(vec![entry("one"); 65]))
                .validate()
                .is_err()
        );
        let mut oversized = entry("next");
        oversized["extra"] = json!("x".repeat(2049));
        assert!(set(0, Hard, json!([oversized])).validate().is_err());
        assert!(
            serde_json::from_value::<WorkLevelEditV1>(json!({
                "schemaVersion":1,"expectedRevision":0,"level":"future","change":{"kind":"reset"}
            }))
            .is_err()
        );
    }

    #[test]
    fn work_levels_never_treat_incomplete_edits_as_resets() {
        for change in [
            json!({"kind":"set"}),
            json!({"kind":"set","choices":null}),
            json!({"kind":"set","choices":[{"providerId":"fixture","model":"test",
                "effort":{"kind":"auto","low":"medium"}}]}),
        ] {
            assert!(
                serde_json::from_value::<WorkLevelEditV1>(json!({
                    "schemaVersion":1,"expectedRevision":1,"level":"hard","change":change
                }))
                .is_err()
            );
        }
    }
}
