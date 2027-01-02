use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::path::PathBuf;

use dure_team::conversation::Visibility;
use dure_team::host::{Caller, Change, Command, Refusal, Reply};
use dure_team::id::{ClientId, PrincipalId, ResourceId};
use dure_team::principal::{OrganizationFacts, OrganizationKind};
use rusqlite::Connection;
use tempfile::TempDir;

use super::support::{
    HARBOR, NOW, Runner, UNDO_13, caller, channel, harbor, harbor_run_by, look, named, org, post,
    principal, reading_roles, run,
};
use crate::apply::apply;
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
    TeamStore::create(directory.path(), org(id), TEAM, Runner::default().ports()).await
}

async fn open(directory: &TempDir, id: &str) -> Result<TeamStore, StoreError> {
    TeamStore::open(directory.path(), org(id), Runner::default().ports()).await
}

/// The files as they are while a host has them open: as a crash would
/// leave them.
fn crashed(directory: &TempDir) -> TempDir {
    let crashed = tempfile::tempdir().expect("a directory");
    for (name, bytes) in files(directory) {
        fs::write(crashed.path().join(name), bytes).expect("copied");
    }
    crashed
}

/// Every file in the directory, with what is in it.
fn files(directory: &TempDir) -> BTreeMap<OsString, Vec<u8>> {
    let files = fs::read_dir(directory.path()).expect("the directory");
    files
        .map(|file| {
            let file = file.expect("a file");
            let bytes = fs::read(file.path()).expect("its bytes");
            (file.file_name(), bytes)
        })
        .collect()
}

/// Changes a closed file as something other than the store.
fn alter(directory: &TempDir, sql: &str) {
    let connection = Connection::open(path(directory)).expect("the file opens");
    connection.execute_batch(sql).expect("the file is changed");
}

/// Takes a closed file back to a version before step 13: what step 13 made
/// goes, then `sql` takes it further back.
fn before_13(directory: &TempDir, sql: &str) {
    alter(directory, &format!("{UNDO_13}{sql}"));
}

#[tokio::test]
async fn a_sealed_name_reads_only_this_organization_and_leaves_the_store_alone() {
    let directory = tempfile::tempdir().unwrap();
    let store = harbor(&directory).await;
    let read = |id| crate::sealed_name(directory.path(), &org(id));
    assert!(matches!(read(HARBOR), Err(StoreError::InUse)));
    store.close().await.unwrap();
    before_13(&directory, "");
    let before = files(&directory);
    assert_eq!(read(HARBOR).unwrap().as_deref(), Some("Harbor"));
    assert!(matches!(
        read("org-other"),
        Err(StoreError::WrongOrganization { .. })
    ));
    let after = files(&directory);
    assert!(after == before, "files after lookup: {:?}", after.keys());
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
                known: 20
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
    let served = store
        .run(caller("prn-mina", NOW), channel("general"))
        .await
        .expect("served");
    served.expect("made");
    let crashed = crashed(&directory);
    let store = open(&crashed, HARBOR).await.expect("opened");
    let found = look(&store, |facts| named(facts, "general")).await;
    assert!(found.expect("looked up").is_some());
}

/// A file this build refuses may have been left by a host that crashed. What
/// that host had not yet written into it is its own to write.
#[tokio::test]
async fn a_refused_file_is_left_as_a_crash_left_it() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    store
        .with(|harbor| {
            let connection = &harbor.connection;
            connection.pragma_update(None, "user_version", 99)
        })
        .await
        .expect("a newer build's file");
    let newer = crashed(&directory);
    let before = files(&newer);
    assert_eq!(before.len(), 2, "the file, and what is not yet in it");
    let refused = open(&newer, HARBOR).await;
    assert!(
        matches!(refused, Err(StoreError::TooNew { found: 99, .. })),
        "{refused:?}"
    );
    assert_eq!(files(&newer), before);

    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let other = crashed(&directory);
    let before = files(&other);
    let refused = open(&other, "org-other").await;
    assert!(
        matches!(refused, Err(StoreError::WrongOrganization { .. })),
        "{refused:?}"
    );
    assert_eq!(files(&other), before);
    drop(store);
    open(&other, HARBOR).await.expect("its own opens");
}

#[tokio::test]
async fn another_program_s_empty_database_is_not_taken_over() {
    for marks in [
        "PRAGMA application_id = 1196444487",
        "PRAGMA user_version = 10300",
    ] {
        let directory = tempfile::tempdir().expect("a directory");
        alter(&directory, marks);
        let before = files(&directory);
        let made = create(&directory, HARBOR).await;
        assert!(
            matches!(made, Err(StoreError::NotATeamStore)),
            "{marks}: {made:?}"
        );
        assert_eq!(files(&directory), before, "{marks}");
    }
}

/// A copy or a backup may have left the file open to others.
#[cfg(unix)]
#[tokio::test]
async fn opening_the_files_leaves_them_to_their_owner() {
    use std::os::unix::fs::PermissionsExt as _;

    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let copied = crashed(&directory);
    let open_to_all = fs::Permissions::from_mode(0o644);
    for name in files(&copied).keys() {
        let file = copied.path().join(name);
        fs::set_permissions(file, open_to_all.clone()).expect("open to all");
    }
    let opened = open(&copied, HARBOR).await.expect("opened");
    for name in files(&copied).keys() {
        let file = fs::metadata(copied.path().join(name)).expect("its facts");
        assert_eq!(file.permissions().mode() & 0o777, 0o600, "{name:?}");
    }
    drop((store, opened));
}

/// Whether any file in the directory has `text` in it.
fn held(directory: &TempDir, text: &str) -> bool {
    let files = files(directory).into_values();
    let mut found = files.map(|bytes| {
        bytes
            .windows(text.len())
            .any(|part| part == text.as_bytes())
    });
    found.any(|found| found)
}

const SECRET: &str = "the launch is on the ninth";

/// Harbor with `general`, and the messages in it, by Mina.
async fn harbor_saying(directory: &TempDir, bodies: &[&str]) -> (TeamStore, ResourceId) {
    let store = harbor(directory).await;
    let made = store.run(mina(), channel("general")).await.expect("served");
    let Ok(Reply::Conversation { id }) = made else {
        panic!("general is made: {made:?}");
    };
    for body in bodies {
        let posted = run(&store, mina(), post(&id, None, body)).await;
        posted.expect("served").expect("posted");
    }
    (store, id)
}

fn mina() -> Caller {
    caller("prn-mina", NOW)
}

fn delete(conversation: &ResourceId, seq: u64) -> Command {
    Command::Delete {
        conversation: conversation.clone(),
        seq,
        signed: None,
    }
}

fn edit(conversation: &ResourceId, seq: u64) -> Command {
    Command::Edit {
        conversation: conversation.clone(),
        seq,
        body: "soon".to_string(),
        signed: None,
    }
}

/// What a message said before it was deleted or changed is in no file once
/// that is answered: not beside the main file, where it was just written,
/// and not in it, where it may have been for weeks.
#[tokio::test]
async fn text_that_is_taken_away_is_in_no_file() {
    let long = [SECRET].repeat(300).join(", ");
    for takes_away in [delete, edit] {
        for body in [SECRET, &long] {
            for written_into_the_file in [false, true] {
                let directory = tempfile::tempdir().expect("a directory");
                let (mut store, id) = harbor_saying(&directory, &[body]).await;
                if written_into_the_file {
                    store.close().await.expect("closed");
                    store = open(&directory, HARBOR).await.expect("opened again");
                }
                assert!(held(&directory, SECRET), "the text was in the files");
                let served = run(&store, mina(), takes_away(&id, 1)).await;
                served.expect("served").expect("taken away");
                assert!(!held(&directory, SECRET), "{written_into_the_file}");
            }
        }
    }
}

/// A host can stop after a delete is stored and before its text is out of
/// the files. Nobody can delete the message again, so opening them does the
/// rest.
#[tokio::test]
async fn text_a_crash_left_behind_goes_when_the_file_is_opened() {
    let directory = tempfile::tempdir().expect("a directory");
    let (store, id) = harbor_saying(&directory, &[SECRET]).await;
    let deleted = Change::DeleteMessage {
        conversation: id,
        seq: 1,
        deleted_at_ms: NOW,
        signed: None,
    };
    store
        .with(move |harbor| apply(&harbor.connection, &org(HARBOR), &[deleted]))
        .await
        .expect("stored, and no more than that");
    let crashed = crashed(&directory);
    assert!(held(&crashed, SECRET), "the text was left behind");
    let store = open(&crashed, HARBOR).await.expect("opened");
    assert!(!held(&crashed, SECRET), "the text is gone");
    drop(store);
}

/// A host whose disk has nothing free can still be opened, to remove
/// someone or to leave.
#[tokio::test]
async fn opening_a_file_that_is_up_to_date_writes_nothing() {
    let directory = tempfile::tempdir().expect("a directory");
    harbor(&directory).await.close().await.expect("closed");
    let before = files(&directory);
    let store = open(&directory, HARBOR).await.expect("opened");
    let now = files(&directory);
    let file = OsString::from("team.sqlite3");
    assert_eq!(now.get(&file), before.get(&file));
    let beside = now.iter().filter(|(name, _)| **name != file);
    for (name, bytes) in beside {
        assert_eq!(bytes.len(), 0, "{name:?}");
    }
    drop(store);
}

#[cfg(unix)]
#[tokio::test]
async fn a_file_that_cannot_be_written_to_is_said_to_be_that() {
    use std::os::unix::fs::PermissionsExt as _;

    let directory = tempfile::tempdir().expect("a directory");
    harbor(&directory).await.close().await.expect("closed");
    let readable = fs::Permissions::from_mode(0o400);
    fs::set_permissions(path(&directory), readable).expect("read-only");
    let refused = open(&directory, HARBOR).await;
    let denied = std::io::ErrorKind::PermissionDenied;
    assert!(
        matches!(&refused, Err(StoreError::Io(why)) if why.kind() == denied),
        "{refused:?}"
    );
}

/// A personal organization is one person's, and says whose.
#[tokio::test]
async fn whose_an_organization_is_is_kept() {
    let directory = tempfile::tempdir().expect("a directory");
    let personal = OrganizationFacts {
        kind: OrganizationKind::Personal,
        person: PrincipalId::new("prn-mina").ok(),
    };
    let ports = Runner::default().ports();
    let made = TeamStore::create(directory.path(), org("org-mina"), personal.clone(), ports).await;
    made.expect("created").close().await.expect("closed");
    let store = open(&directory, "org-mina").await.expect("opened");
    let found = look(&store, |facts| facts.organization(&org("org-mina"))).await;
    assert_eq!(found.expect("looked up"), Some(personal));
}

/// A file that is put back as it was is asked for new ids again. It gives
/// none that the later file gave.
#[tokio::test]
async fn a_restored_file_gives_no_id_again() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let restored = crashed(&directory);
    let restored = open(&restored, HARBOR).await.expect("opened");
    let mut made = Vec::new();
    for store in [&store, &restored] {
        let served = store.run(caller("prn-mina", NOW), channel("general")).await;
        let Ok(Reply::Conversation { id }) = served.expect("served") else {
            panic!("general is made");
        };
        made.push(id);
    }
    assert_ne!(made[0], made[1]);
}

/// A file of the version before, with a message in it that nobody signed. It
/// opens, the message is there as it was, and what is written from now on is
/// kept with its signature.
#[tokio::test]
async fn messages_from_before_they_were_signed_stay_as_they_were() {
    let directory = tempfile::tempdir().expect("a directory");
    let mina = || caller("prn-mina", NOW);
    let runner = Runner::default();
    let store = harbor_run_by(&directory, &runner).await;
    let made = store.run(mina(), channel("general")).await.expect("served");
    let Ok(Reply::Conversation { id }) = made else {
        panic!("general is made: {made:?}");
    };
    let posted = run(&store, mina(), post(&id, None, "before")).await;
    posted.expect("served").expect("posted");
    store.close().await.expect("closed");
    before_13(
        &directory,
        "DROP TABLE home_seen;
         DROP TABLE home_held;
         DROP TABLE home_turn;
         DROP TABLE delivery;
         DROP TABLE agent_manager;
         DROP TABLE agent;
         ALTER TABLE organization DROP COLUMN freeze;
         ALTER TABLE audit DROP COLUMN about;
         ALTER TABLE organization DROP COLUMN frozen;
         DROP INDEX IF EXISTS conversation_by_looks;
         ALTER TABLE conversation DROP COLUMN name_looks;
         ALTER TABLE message DROP COLUMN device;
         ALTER TABLE message DROP COLUMN sent_at_ms;
         ALTER TABLE message DROP COLUMN signed;
         PRAGMA user_version = 2;",
    );

    let store = TeamStore::open(directory.path(), org(HARBOR), runner.ports())
        .await
        .expect("opened");
    let posted = run(&store, mina(), post(&id, None, "after")).await;
    posted.expect("served").expect("posted");
    let kept = look(&store, move |facts| {
        [1, 2].map(|seq| facts.message(&id, seq).expect("a message"))
    });
    let [before, after] = kept.await.expect("looked up");
    assert_eq!(before.body, "before");
    assert_eq!(
        (before.device, before.sent_at_ms, before.signed),
        (None, None, None)
    );
    assert_eq!(after.device.expect("a device").as_str(), "dev-mina");
    assert_eq!(after.sent_at_ms, Some(NOW.unsigned_abs()));
    assert!(after.signed.is_some());
}

/// A file of the version before, with channels in it, two of which look the
/// same, and one whose name another program wrote as no UTF-8. It opens, each
/// has what its name looks like from then on, and a third that looks the same
/// is refused.
#[tokio::test]
async fn channels_from_before_know_what_their_names_look_like() {
    let directory = tempfile::tempdir().expect("a directory");
    let mina = || caller("prn-mina", NOW);
    let runner = Runner::default();
    let store = harbor_run_by(&directory, &runner).await;
    for name in ["general", "plans", "ops"] {
        let made = store.run(mina(), channel(name)).await.expect("served");
        assert!(matches!(made, Ok(Reply::Conversation { .. })), "{made:?}");
    }
    store.close().await.expect("closed");
    // The same as "plans", with a Cyrillic а, before anything said so.
    before_13(
        &directory,
        "DROP TABLE home_seen;
         DROP TABLE home_held;
         DROP TABLE home_turn;
         DROP TABLE delivery;
         DROP TABLE agent_manager;
         DROP TABLE agent;
         ALTER TABLE organization DROP COLUMN freeze;
         ALTER TABLE audit DROP COLUMN about;
         ALTER TABLE organization DROP COLUMN frozen;
         DROP INDEX IF EXISTS conversation_by_looks;
         ALTER TABLE conversation DROP COLUMN name_looks;
         UPDATE conversation SET name = 'pl\u{430}ns' WHERE name = 'general';
         UPDATE conversation SET name = CAST(X'6f70ff' AS TEXT) WHERE name = 'ops';
         PRAGMA user_version = 3;",
    );

    let store = TeamStore::open(directory.path(), org(HARBOR), runner.ports())
        .await
        .expect("opened");
    for name in ["plans", "pl\u{430}ns", "p\u{217c}ans", "general"] {
        let found = look(&store, move |facts| named(facts, name)).await;
        let found = found.expect("looked up");
        assert_eq!(found.is_some(), name != "general", "{name}");
    }
    let third = store.run(mina(), channel("p\u{217c}ans")).await;
    assert_eq!(third.expect("served"), Err(Refusal::NameTaken));
}

/// The table of conversations of version 4, where a channel's name was one
/// channel's in the whole organization.
const VERSION_4: &str = "
    PRAGMA foreign_keys = OFF;
    DROP TABLE home_seen;
    DROP TABLE home_held;
    DROP TABLE home_turn;
    DROP TABLE delivery;
    DROP TABLE agent_manager;
    DROP TABLE agent;
    ALTER TABLE organization DROP COLUMN freeze;
    ALTER TABLE audit DROP COLUMN about;
    ALTER TABLE organization DROP COLUMN frozen;
    CREATE TABLE conversation_before (
        id TEXT NOT NULL PRIMARY KEY,
        organization_id TEXT NOT NULL REFERENCES organization (id),
        kind TEXT NOT NULL,
        visibility TEXT NOT NULL,
        name TEXT UNIQUE,
        party TEXT,
        other_party TEXT,
        last_seq INTEGER NOT NULL,
        purged_through INTEGER NOT NULL,
        name_looks TEXT,
        UNIQUE (party, other_party),
        CHECK ((party IS NULL) = (other_party IS NULL))
    ) STRICT, WITHOUT ROWID;
    INSERT INTO conversation_before SELECT * FROM conversation;
    DROP TABLE conversation;
    ALTER TABLE conversation_before RENAME TO conversation;
    CREATE INDEX conversation_by_looks ON conversation (name_looks);
    PRAGMA user_version = 4;";

/// A file of version 4 with a channel and a message in it. It opens with the
/// message where it was, and from then on two private channels may share a
/// name, as two people who do not see each other's make them (D0 11).
#[tokio::test]
async fn a_name_from_before_becomes_one_among_what_someone_sees() {
    let directory = tempfile::tempdir().expect("a directory");
    let runner = Runner::default();
    let store = harbor_run_by(&directory, &runner).await;
    let made = store.run(caller("prn-mina", NOW), channel("general")).await;
    let Ok(Reply::Conversation { id }) = made.expect("served") else {
        panic!("general is made");
    };
    let posted = run(&store, caller("prn-mina", NOW), post(&id, None, "before")).await;
    posted.expect("served").expect("posted");
    store.close().await.expect("closed");
    before_13(&directory, VERSION_4);

    let store = TeamStore::open(directory.path(), org(HARBOR), runner.ports())
        .await
        .expect("opened");
    let kept = look(&store, move |facts| facts.message(&id, 1).map(|it| it.body)).await;
    assert_eq!(kept.expect("looked up").as_deref(), Some("before"));
    let mut made = Vec::new();
    for person in ["prn-theo", "prn-zoe"] {
        let private = Command::CreateChannel {
            name: "plans".to_string(),
            visibility: Visibility::Private,
            client_id: ClientId::new("c-plans").expect("an id"),
        };
        let served = store.run(caller(person, NOW), private).await;
        let Ok(Reply::Conversation { id }) = served.expect("served") else {
            panic!("{person}'s plans is made");
        };
        // Each sees their own.
        let seen = look(&store, move |facts| {
            facts.channels_like("plans", &principal(person), &reading_roles(), 3)
        });
        assert_eq!(seen.await.expect("looked up"), std::slice::from_ref(&id));
        made.push(id);
    }
    assert_ne!(made[0], made[1]);
}

/// What a migration leaves that refers to nothing is not kept: the file stays
/// as it was, and does not open.
#[tokio::test]
async fn a_migration_keeps_no_reference_to_nothing() {
    let directory = tempfile::tempdir().expect("a directory");
    let store = harbor(&directory).await;
    let made = store.run(caller("prn-mina", NOW), channel("general")).await;
    let Ok(Reply::Conversation { id }) = made.expect("served") else {
        panic!("general is made");
    };
    let posted = run(&store, caller("prn-mina", NOW), post(&id, None, "lost")).await;
    posted.expect("served").expect("posted");
    store.close().await.expect("closed");
    before_13(&directory, VERSION_4);
    let lost = format!("PRAGMA foreign_keys = OFF; DELETE FROM conversation WHERE id = '{id}'");
    alter(&directory, &lost);
    let before = fs::read(path(&directory)).expect("the file");

    let opened = open(&directory, HARBOR).await;
    assert!(
        matches!(
            &opened,
            Err(StoreError::Corrupt {
                what: "a reference",
                ..
            })
        ),
        "{:?}",
        opened.map(|_| ())
    );
    assert_eq!(fs::read(path(&directory)).expect("the file"), before);
}

/// What its host writes to freeze the organization, stored as a host does.
async fn frozen_by_its_host(store: &TeamStore) -> bool {
    let froze = store.serve(|host, _| {
        let changes = dure_team::host::freeze(host);
        let froze = !changes.is_empty();
        dure_team::host::Served {
            answer: Ok(froze),
            changes,
            effects: Vec::new(),
        }
    });
    froze.await.expect("served").expect("frozen")
}

/// A freeze is kept in the file: after a restart the organization is still
/// frozen and still refuses what it refused, until its owner opens it.
#[tokio::test]
async fn a_freeze_outlasts_a_restart() {
    let directory = tempfile::tempdir().expect("a directory");
    let runner = Runner::default();
    let store = harbor_run_by(&directory, &runner).await;
    assert!(frozen_by_its_host(&store).await);
    assert!(!frozen_by_its_host(&store).await, "frozen once");
    store.close().await.expect("closed");

    let store = TeamStore::open(directory.path(), org(HARBOR), runner.ports())
        .await
        .expect("opened");
    let frozen = look(&store, |facts| (facts.frozen(), facts.freezes())).await;
    assert_eq!(frozen.expect("looked up"), (true, 1));
    let made = store.run(caller("prn-mina", NOW), channel("general")).await;
    assert_eq!(made.expect("served"), Err(Refusal::Frozen));
}

/// A file of version 7 holds whether the organization is frozen, and no
/// number for it: one that was frozen opens frozen as its first freeze, so
/// an unfreeze answers it, and the next freeze is the second.
#[tokio::test]
async fn a_freeze_from_before_its_number_is_the_first() {
    let directory = tempfile::tempdir().expect("a directory");
    let runner = Runner::default();
    let store = harbor_run_by(&directory, &runner).await;
    assert!(frozen_by_its_host(&store).await);
    store.close().await.expect("closed");
    before_13(
        &directory,
        "DROP TABLE home_seen;
         DROP TABLE home_held;
         DROP TABLE home_turn;
         DROP TABLE delivery;
         DROP TABLE agent_manager;
         DROP TABLE agent;
         ALTER TABLE organization DROP COLUMN freeze;
         ALTER TABLE audit DROP COLUMN about;
         PRAGMA user_version = 7;",
    );

    let store = TeamStore::open(directory.path(), org(HARBOR), runner.ports())
        .await
        .expect("opened");
    let frozen = look(&store, |facts| (facts.frozen(), facts.freezes())).await;
    assert_eq!(frozen.expect("looked up"), (true, 1));
}

/// A file of version 8 knows whom an audit entry is about and has no freeze
/// number yet: its freeze opens as the first, as one of version 7 does.
#[tokio::test]
async fn a_freeze_of_a_file_of_version_8_is_the_first() {
    let directory = tempfile::tempdir().expect("a directory");
    let runner = Runner::default();
    let store = harbor_run_by(&directory, &runner).await;
    assert!(frozen_by_its_host(&store).await);
    store.close().await.expect("closed");
    before_13(
        &directory,
        "DROP TABLE home_seen;
         DROP TABLE home_held;
         DROP TABLE home_turn;
         DROP TABLE delivery;
         DROP TABLE agent_manager;
         DROP TABLE agent;
         ALTER TABLE organization DROP COLUMN freeze;
         PRAGMA user_version = 8;",
    );

    let store = TeamStore::open(directory.path(), org(HARBOR), runner.ports())
        .await
        .expect("opened");
    let frozen = look(&store, |facts| (facts.frozen(), facts.freezes())).await;
    assert_eq!(frozen.expect("looked up"), (true, 1));
}

/// A file of version 6 holds an organization that was never frozen, and its
/// host can freeze it once it is opened.
#[tokio::test]
async fn an_organization_from_before_was_never_frozen() {
    let directory = tempfile::tempdir().expect("a directory");
    let runner = Runner::default();
    harbor_run_by(&directory, &runner)
        .await
        .close()
        .await
        .expect("closed");
    before_13(
        &directory,
        "DROP TABLE home_seen;
         DROP TABLE home_held;
         DROP TABLE home_turn;
         DROP TABLE delivery;
         DROP TABLE agent_manager;
         DROP TABLE agent;
         ALTER TABLE organization DROP COLUMN freeze;
         ALTER TABLE audit DROP COLUMN about;
         ALTER TABLE organization DROP COLUMN frozen;
         PRAGMA user_version = 6;",
    );

    let store = TeamStore::open(directory.path(), org(HARBOR), runner.ports())
        .await
        .expect("opened");
    let frozen = look(&store, |facts| facts.frozen()).await;
    assert!(!frozen.expect("looked up"));
    let made = store.run(caller("prn-mina", NOW), channel("general")).await;
    assert!(matches!(
        made.expect("served"),
        Ok(Reply::Conversation { .. })
    ));
    assert!(frozen_by_its_host(&store).await);
}

#[tokio::test]
async fn a_card_records_use_once_before_a_crash_and_forgets_it_on_delete() {
    let directory = tempfile::tempdir().unwrap();
    let (store, conversation) = harbor_saying(&directory, &["card", "later"]).await;
    let key = conversation.clone();
    let id = look(&store, move |facts| facts.message(&key, 1).unwrap().id)
        .await
        .unwrap();
    assert!(store.use_secret(id.clone(), NOW).await.is_err());
    store.with(|org| {
        let ask = r#"{"response":{"kind":"secret","label":"deploy","name":"KEY","command":"publish","folder":"/work"},"state":"answered","settledAtMs":1,"settledBy":2}"#;
        org.connection.execute("UPDATE message SET ask = ?1", [ask]).unwrap();
    }).await;
    store.use_secret(id.clone(), NOW).await.unwrap();
    let key = conversation.clone();
    let later = look(&store, move |facts| facts.message(&key, 2).unwrap().id)
        .await
        .unwrap();
    store.use_secret(later, NOW + 1).await.unwrap();
    assert_eq!(
        store
            .used_secrets(conversation.clone(), None, 1)
            .await
            .unwrap()[0]
            .seq,
        2
    );
    let copy = crashed(&directory);
    store.close().await.unwrap();
    let reopened = open(&copy, HARBOR).await.unwrap();
    assert!(reopened.use_secret(id.clone(), NOW + 1).await.is_err());
    let used = reopened
        .used_secrets(conversation.clone(), Some(1), 1)
        .await
        .unwrap();
    assert_eq!(used.len(), 1);
    assert_eq!(
        (used[0].seq, used[0].given_at_ms, used[0].used_at_ms),
        (1, 1, NOW)
    );
    run(&reopened, mina(), delete(&conversation, 1))
        .await
        .unwrap()
        .unwrap();
    assert!(
        reopened
            .used_secrets(conversation, Some(1), 1)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(reopened.use_secret(id, NOW + 2).await.is_err());
}

#[tokio::test]
async fn a_phone_offer_in_step_seventeen_keeps_the_name_on_the_private_row() {
    let directory = tempfile::tempdir().unwrap();
    let (store, conversation) = harbor_saying(&directory, &["card"]).await;
    let message = look(&store, move |facts| {
        facts.message(&conversation, 1).unwrap()
    })
    .await
    .unwrap();
    store
        .with(|org| {
            let sample = r#"{"label":"Publishing","source":"phone","phoneName":"Pocket"}"#;
            org.connection
                .execute("UPDATE message SET secret_offer=?1 WHERE seq=1", [sample])
                .unwrap();
        })
        .await;
    store
        .release_offer(message.id.clone(), NOW, "publish".into())
        .await
        .unwrap();
    let copy = crashed(&directory);
    store.close().await.unwrap();
    let reopened = open(&copy, HARBOR).await.unwrap();
    let record = reopened.secret_offer(message.id).await.unwrap().unwrap();
    assert_eq!(record.source, "phone");
    assert_eq!(record.phone_name.as_deref(), Some("Pocket"));
    assert_eq!(record.command.as_deref(), Some("publish"));
}

#[tokio::test]
async fn only_the_local_record_keeps_an_offer_and_its_single_release() {
    let directory = tempfile::tempdir().unwrap();
    let (store, conversation) = harbor_saying(&directory, &["card", "ordinary"]).await;
    let key = conversation.clone();
    let id = look(&store, move |facts| facts.message(&key, 1).unwrap().id)
        .await
        .unwrap();
    assert!(store.secret_offer(id.clone()).await.unwrap().is_none());
    assert!(
        store
            .release_offer(id.clone(), NOW, "publish".into())
            .await
            .is_err()
    );
    store.with(|org| {
        org.connection.execute("UPDATE message SET secret_offer=json_object('source','computer','label','deploy') WHERE seq=1", []).unwrap();
    }).await;
    run(&store, mina(), edit(&conversation, 1))
        .await
        .unwrap()
        .unwrap();
    let key = conversation.clone();
    let before = look(&store, move |facts| facts.message(&key, 1).unwrap())
        .await
        .unwrap();
    store
        .release_offer(id.clone(), NOW, "publish".into())
        .await
        .unwrap();
    let copy = crashed(&directory);
    store.close().await.unwrap();
    let reopened = open(&copy, HARBOR).await.unwrap();
    assert!(
        reopened
            .release_offer(id.clone(), NOW + 1, "again".into())
            .await
            .is_err()
    );
    let record = reopened.secret_offer(id.clone()).await.unwrap().unwrap();
    assert_eq!(record.source, "computer");
    assert_eq!(record.label, "deploy");
    assert_eq!(record.command.as_deref(), Some("publish"));
    assert_eq!(record.used_at_ms, Some(NOW));
    let key = conversation.clone();
    let after = look(&reopened, move |facts| facts.message(&key, 1).unwrap())
        .await
        .unwrap();
    let wire = serde_json::to_string(&after).unwrap();
    assert_eq!(wire, serde_json::to_string(&before).unwrap());
    assert!(
        !["secret", "deploy", "publish"]
            .iter()
            .any(|word| wire.contains(word))
    );
    run(&reopened, mina(), delete(&conversation, 1))
        .await
        .unwrap()
        .unwrap();
    reopened
        .with(|org| {
            let count: i64 = org
                .connection
                .query_row("SELECT count(secret_offer) FROM message", [], |row| {
                    row.get(0)
                })
                .unwrap();
            assert_eq!(count, 0);
        })
        .await;
}

#[tokio::test]
async fn the_private_deadline_survives_reopening_and_goes_with_its_message() {
    use crate::SecretEnd;
    let directory = tempfile::tempdir().unwrap();
    let (store, conversation) = harbor_saying(&directory, &["card", "later"]).await;
    let key = conversation.clone();
    let id = look(&store, move |facts| facts.message(&key, 1).unwrap().id)
        .await
        .unwrap();
    let message = id.clone();
    store.with(move |org| {
        let ask = r#"{"response":{"kind":"secret","label":"deploy","name":"KEY","command":"publish","folder":"/work"},"state":"answered","settledAtMs":1,"settledBy":2}"#;
        org.connection.execute("UPDATE message SET ask = ?1 WHERE seq = 1", [ask]).unwrap();
        crate::home::write(&org.connection, &dure_team::home::HomeChange::SecretDeadline {
            message, deadline_ms: NOW+1,
        }).unwrap();
    }).await;
    assert_eq!(
        store.waiting_secrets().await.unwrap(),
        [Some((id.clone(), NOW + 1))]
    );
    assert!(
        store
            .end_wait(id.clone(), SecretEnd::Stopped, NOW)
            .await
            .unwrap()
    );
    store.close().await.unwrap();
    let store = open(&directory, HARBOR).await.unwrap();
    assert!(store.waiting_secrets().await.unwrap().is_empty());
    assert!(
        !store
            .end_wait(id.clone(), SecretEnd::TimeUp, NOW + 1)
            .await
            .unwrap()
    );
    assert!(store.use_secret(id, NOW).await.is_err());
    let (wait, _) = store
        .secret_wait(conversation.clone(), 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(wait.end, Some(SecretEnd::Stopped));
    assert_eq!(wait.ended_at_ms, Some(NOW));
    run(&store, mina(), delete(&conversation, 1))
        .await
        .unwrap()
        .unwrap();
    assert!(store.secret_wait(conversation, 1).await.unwrap().is_none());
}

#[tokio::test]
async fn a_timed_offer_keeps_the_latest_release_readable_by_the_first_step_18_build() {
    #[derive(serde::Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Before {
        label: String,
        source: String,
        phone_name: Option<String>,
        command: Option<String>,
        used_at_ms: Option<i64>,
    }
    let directory = tempfile::tempdir().unwrap();
    let (store, conversation) = harbor_saying(&directory, &["card"]).await;
    let id = look(&store, move |facts| {
        facts.message(&conversation, 1).unwrap().id
    })
    .await
    .unwrap();
    store.with(|org| {
        org.connection.execute("UPDATE message SET secret_offer=json_object('source','computer','label','deploy'), secret_wait=json_object('deadlineMs',?1) WHERE seq=1",[NOW+20]).unwrap();
    }).await;
    for i in 1..=2 {
        store
            .release_offer(id.clone(), NOW + i, format!("publish {i}"))
            .await
            .unwrap();
    }
    let old: Before = store
        .with(|org| {
            let text: String = org
                .connection
                .query_row("SELECT secret_offer FROM message WHERE seq=1", [], |row| {
                    row.get(0)
                })
                .unwrap();
            serde_json::from_str(&text).unwrap()
        })
        .await;
    assert_eq!(old.label, "deploy");
    assert_eq!(old.source, "computer");
    assert!(old.phone_name.is_none());
    assert_eq!(old.command.as_deref(), Some("publish 2"));
    assert_eq!(old.used_at_ms, Some(NOW + 2));
    assert!(
        store
            .end_wait(id.clone(), crate::SecretEnd::TakenBack, NOW + 3)
            .await
            .unwrap()
    );
    assert!(
        store
            .release_offer(id, NOW + 4, "third".into())
            .await
            .is_err()
    );
}
