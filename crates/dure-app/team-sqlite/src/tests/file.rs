use std::fs;
use std::path::PathBuf;

use dure_team::host::Command;
use dure_team::id::ClientId;
use dure_team::memory::Ids;
use dure_team::principal::{OrganizationFacts, OrganizationKind};
use rusqlite::Connection;
use tempfile::TempDir;

use super::support::{HARBOR, NOW, caller, harbor, look, org};
use crate::error::StoreError;
use crate::store::TeamStore;

const TEAM: OrganizationFacts = OrganizationFacts {
    kind: OrganizationKind::Team,
    person: None,
};

fn path(directory: &TempDir) -> PathBuf {
    directory.path().join("team.sqlite3")
}

async fn create(directory: &TempDir, id: &str) -> Result<TeamStore, StoreError> {
    TeamStore::create(directory.path(), org(id), TEAM, Box::new(Ids::default())).await
}

async fn open(directory: &TempDir, id: &str) -> Result<TeamStore, StoreError> {
    TeamStore::open(directory.path(), org(id), Box::new(Ids::default())).await
}

/// Changes a closed file as something other than the store.
fn alter(directory: &TempDir, sql: &str) {
    let connection = Connection::open(path(directory)).expect("the file opens");
    connection.execute_batch(sql).expect("the file is changed");
}

#[tokio::test]
async fn a_file_is_one_organization_s_and_opens_as_no_other() {
    let directory = tempfile::tempdir().expect("a directory");
    create(&directory, HARBOR)
        .await
        .expect("created")
        .close()
        .await
        .expect("closed");

    let other = open(&directory, "org-other").await;
    assert!(
        matches!(&other, Err(StoreError::WrongOrganization { found }) if found == &org(HARBOR)),
        "{other:?}"
    );
    let store = open(&directory, HARBOR).await.expect("its own opens");
    let facts = look(&store, |facts| facts.organization(&org(HARBOR))).await;
    assert_eq!(facts.expect("looked up"), Some(TEAM));
}

#[tokio::test]
async fn a_new_organization_never_replaces_one() {
    let directory = tempfile::tempdir().expect("a directory");
    create(&directory, HARBOR)
        .await
        .expect("created")
        .close()
        .await
        .expect("closed");
    for id in [HARBOR, "org-other"] {
        let again = create(&directory, id).await;
        assert!(matches!(again, Err(StoreError::Exists)), "{again:?}");
    }
    open(&directory, HARBOR).await.expect("it is still there");
}

#[tokio::test]
async fn a_file_whose_making_was_interrupted_is_none_and_can_be_made() {
    let directory = tempfile::tempdir().expect("a directory");
    let missing = open(&directory, HARBOR).await;
    assert!(matches!(missing, Err(StoreError::Missing)), "{missing:?}");
    assert!(!path(&directory).exists(), "looking makes no file");

    fs::write(path(&directory), b"").expect("an empty file");
    let unfinished = open(&directory, HARBOR).await;
    assert!(
        matches!(unfinished, Err(StoreError::Missing)),
        "{unfinished:?}"
    );
    create(&directory, HARBOR).await.expect("made now");
}

#[tokio::test]
async fn one_process_has_the_file_at_a_time() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = create(&directory, HARBOR).await.expect("created");
    for second in [
        open(&directory, HARBOR).await,
        create(&directory, HARBOR).await,
    ] {
        assert!(matches!(second, Err(StoreError::InUse)), "{second:?}");
    }
    // Nothing else reads it either.
    let reader = Connection::open(path(&directory)).expect("a handle");
    reader
        .busy_timeout(std::time::Duration::ZERO)
        .expect("no waiting");
    let read = reader.query_row("SELECT id FROM organization", [], |row| {
        row.get::<_, String>(0)
    });
    assert!(read.is_err(), "{read:?}");
    drop(reader);

    store.close().await.expect("closed");
    open(&directory, HARBOR).await.expect("free again");
}

#[tokio::test]
async fn a_file_this_build_does_not_know_is_left_as_it_is() {
    let directory = tempfile::tempdir().expect("a directory");
    create(&directory, HARBOR)
        .await
        .expect("created")
        .close()
        .await
        .expect("closed");
    alter(&directory, "PRAGMA user_version = 99");
    let before = fs::read(path(&directory)).expect("the file");
    let newer = open(&directory, HARBOR).await;
    assert!(
        matches!(
            newer,
            Err(StoreError::TooNew {
                found: 99,
                known: 1
            })
        ),
        "{newer:?}"
    );
    assert_eq!(fs::read(path(&directory)).expect("the file"), before);

    // Another program's database, and no database at all.
    let directory = tempfile::tempdir().expect("a directory");
    alter(&directory, "CREATE TABLE notes (text TEXT)");
    let before = fs::read(path(&directory)).expect("the file");
    for foreign in [
        open(&directory, HARBOR).await,
        create(&directory, HARBOR).await,
    ] {
        assert!(
            matches!(foreign, Err(StoreError::NotATeamStore)),
            "{foreign:?}"
        );
    }
    assert_eq!(fs::read(path(&directory)).expect("the file"), before);

    let directory = tempfile::tempdir().expect("a directory");
    let text = "these are some notes, not a database. ".repeat(40);
    fs::write(path(&directory), &text).expect("a file");
    for foreign in [
        open(&directory, HARBOR).await,
        create(&directory, HARBOR).await,
    ] {
        assert!(
            matches!(foreign, Err(StoreError::NotATeamStore)),
            "{foreign:?}"
        );
    }
    assert_eq!(
        fs::read_to_string(path(&directory)).expect("the file"),
        text
    );
}

#[cfg(unix)]
#[tokio::test]
async fn only_its_owner_reads_the_files() {
    use std::os::unix::fs::PermissionsExt as _;

    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let files: Vec<_> = fs::read_dir(directory.path())
        .expect("the directory")
        .map(|file| file.expect("a file"))
        .collect();
    assert!(files.len() > 1, "the file and what is not yet in it");
    for file in files {
        let mode = file.metadata().expect("its facts").permissions().mode();
        assert_eq!(mode & 0o777, 0o600, "{:?}", file.file_name());
    }
    drop(store);
}

/// What was answered is on the disk before it is answered: a log that lost
/// its end would give the same numbers to other things.
#[tokio::test]
async fn an_answer_waits_for_the_disk() {
    async fn closes_having_waited(store: TeamStore) {
        let set = store
            .with(|harbor| {
                let connection = &harbor.connection;
                let value = |name| connection.pragma_query_value(None, name, |row| row.get(0));
                ["synchronous", "fullfsync", "foreign_keys"].map(value)
            })
            .await;
        // `FULL` is 2, and the others are on.
        assert_eq!(set, [Ok(2_i64), Ok(1), Ok(1)]);
        store.close().await.expect("closed");
    }
    let directory = tempfile::tempdir().expect("a directory");
    closes_having_waited(create(&directory, HARBOR).await.expect("created")).await;
    closes_having_waited(open(&directory, HARBOR).await.expect("opened")).await;
}

/// What was stored is there after the process that stored it is gone
/// without closing anything.
#[tokio::test]
async fn what_was_answered_survives_a_host_that_never_closed() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let create = Command::CreateChannel {
        name: "general".to_string(),
        visibility: dure_team::conversation::Visibility::Open,
        client_id: ClientId::new("c-1").expect("an id"),
    };
    let served = store
        .run(caller("prn-mina", NOW), create)
        .await
        .expect("served");
    served.answer.expect("made");
    // The files as a crash would leave them.
    let crashed = tempfile::tempdir().expect("a directory");
    for file in fs::read_dir(directory.path()).expect("the directory") {
        let file = file.expect("a file");
        fs::copy(file.path(), crashed.path().join(file.file_name())).expect("copied");
    }
    let store = open(&crashed, HARBOR).await.expect("opened");
    let found = look(&store, |facts| facts.channel_named("general")).await;
    assert!(found.expect("looked up").is_some());
}
