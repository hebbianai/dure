//! The file an organization is in: whose it is, which form it has, and that
//! only one process has it.

use std::fmt::Write as _;
use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

use dure_team::conversation::looks_like;
use dure_team::id::OrgId;
use dure_team::principal::OrganizationFacts;
use rusqlite::config::DbConfig;
use rusqlite::functions::FunctionFlags;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, MAIN_DB, OpenFlags, OptionalExtension, TransactionBehavior, params};

use crate::agent;
use crate::error::StoreError;
use crate::home;
use crate::member;
use crate::row;
use crate::statement as sql;

const FILE: &str = "team.sqlite3";

/// What marks a SQLite file as one of these: `DrTm`.
pub(crate) const APPLICATION_ID: i64 = 0x4472_546d;

/// What takes the file from each version to the next. A new file runs all
/// of them. One that has shipped is never changed: the next change to the
/// tables is another entry.
pub(crate) const MIGRATIONS: &[&str] = &[
    include_str!("schema.sql"),
    include_str!("member/schema.sql"),
    include_str!("message.sql"),
    include_str!("names.sql"),
    include_str!("visible_names.sql"),
    include_str!("looks_by_key.sql"),
    include_str!("frozen.sql"),
    include_str!("audit_about.sql"),
    include_str!("freeze_number.sql"),
    include_str!("agent/schema.sql"),
    include_str!("agent/one_per_agent.sql"),
    include_str!("home/schema.sql"),
    include_str!("kept.sql"),
    include_str!("files.sql"),
    include_str!("decisions.sql"),
    include_str!("secret.sql"),
    include_str!("offer.sql"),
    include_str!("deadline.sql"),
    include_str!("versions.sql"),
    include_str!("agent/update.sql"),
    include_str!("quote.sql"),
];

/// Makes the file for a new organization, with `first` writing what it
/// holds from the start in the same step as its tables. When `first` says
/// no, nothing is kept, and the file holds nothing. A file that exists but
/// holds nothing is one whose making was interrupted, or said no to, and is
/// made now.
pub(crate) fn create<T, No>(
    directory: &Path,
    first: impl FnOnce(&Connection) -> Result<Result<T, No>, StoreError>,
) -> Result<Result<(Connection, T), No>, StoreError> {
    let path = directory.join(FILE);
    reserve(&path)?;
    let mut connection = connect(&path)?;
    if version(&connection)?.is_some() {
        return Err(StoreError::Exists);
    }
    take(&connection, &path)?;
    Ok(migrate(&mut connection, 0, first)?.map(|made| (connection, made)))
}

/// What a new organization holds when it is stored with no more than what
/// the policy needs to know of it.
pub(crate) fn organization(
    organization: &OrgId,
    facts: &OrganizationFacts,
) -> impl FnOnce(&Connection) -> Result<Result<(), std::convert::Infallible>, StoreError> {
    move |connection| {
        let values = params![
            organization.as_str(),
            row::name(&facts.kind)?,
            facts.person.as_ref().map(|person| person.as_str()),
        ];
        sql::FOUND_ORGANIZATION.write_one(connection, values)?;
        Ok(Ok(()))
    }
}

/// Opens the file of `organization`, and no other.
pub(crate) fn open(directory: &Path, organization: &OrgId) -> Result<Connection, StoreError> {
    let path = directory.join(FILE);
    if !path.try_exists()? {
        return Err(StoreError::Missing);
    }
    let mut connection = connect(&path)?;
    let version = pinned_version(&connection, organization)?;
    take(&connection, &path)?;
    // Nothing is written to open a file that is up to date, so one opens
    // on a disk with nothing free.
    if version < MIGRATIONS.len() as i64 {
        let up_to_date: Result<(), std::convert::Infallible> =
            migrate(&mut connection, version, |_| Ok(Ok(())))?;
        let Ok(()) = up_to_date;
    }
    // A host that stopped between a delete and this left the text beside
    // the file. Asking for the delete again would change nothing, so it is
    // done here. The file opens whether or not there is room for it.
    let _ = forget(&connection);
    Ok(connection)
}

/// The name of a team no longer hosted here, or none if it was never
/// sealed. Call only after closing the store, under the host lock.
///
/// # Errors
/// When the file cannot be read as this organization's store.
pub fn sealed_name(directory: &Path, organization: &OrgId) -> Result<Option<String>, StoreError> {
    // Even a read-only connection can create WAL and shared memory files.
    // Immutable mode leaves the directory alone but ignores uncheckpointed
    // changes, so refuse a store with a journal still beside it.
    let path = directory.join(FILE);
    if path.with_extension("sqlite3-wal").try_exists()? {
        return Err(StoreError::InUse);
    }
    let mut uri = String::from("file:");
    for byte in path.as_os_str().as_encoded_bytes() {
        write!(uri, "%{byte:02X}").expect("writing to a string");
    }
    uri.push_str("?immutable=1");
    let flags = OpenFlags::SQLITE_OPEN_READ_ONLY
        | OpenFlags::SQLITE_OPEN_NOFOLLOW
        | OpenFlags::SQLITE_OPEN_URI;
    let connection = Connection::open_with_flags(uri, flags)?;
    pinned_version(&connection, organization)?;
    if member::head(&connection)?.is_none_or(|head| head.seq == 0) {
        return Ok(None);
    }
    Ok(member::charter(&connection)?.map(|charter| charter.name))
}

fn pinned_version(connection: &Connection, organization: &OrgId) -> Result<i64, StoreError> {
    // This store writes nothing before the file is known to be one this
    // build reads. SQLite does one thing on its own when it first reads: it
    // undoes what another program left half written.
    let version = version(connection)?.ok_or(StoreError::Missing)?;
    let known = MIGRATIONS.len() as i64;
    if version > known {
        return Err(StoreError::TooNew {
            found: version,
            known,
        });
    }
    let found: OrgId = sql::PINNED
        .one(connection, [], row::id)?
        .ok_or(StoreError::Missing)?;
    if &found != organization {
        return Err(StoreError::WrongOrganization { found });
    }
    Ok(version)
}

/// Creates the file, for its owner alone, unless it is there.
fn reserve(path: &Path) -> Result<(), StoreError> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(_) => Ok(()),
        Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(error.into()),
    }
}

/// Leaves the file, and what is not yet in it, to its owner alone, whatever
/// a copy or a backup made of that.
#[cfg(unix)]
fn keep_private(path: &Path) -> Result<(), StoreError> {
    use std::fs;
    use std::os::unix::fs::PermissionsExt as _;

    for file in [path, &path.with_extension("sqlite3-wal")] {
        match fs::set_permissions(file, fs::Permissions::from_mode(0o600)) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error.into()),
            _ => {}
        }
    }
    Ok(())
}

#[cfg(not(unix))]
fn keep_private(_path: &Path) -> Result<(), StoreError> {
    Ok(())
}

/// Connects to a file that exists, and takes it for this connection alone:
/// an organization has one host, and the host one writer. Whoever else
/// tries is told at once. Until the file is known to be one of ours
/// ([`take`]), closing it does not write into it what a host that crashed
/// had left beside it.
pub(crate) fn connect(path: &Path) -> Result<Connection, StoreError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(path, flags)?;
    // SQLite opens a file it may not write to for reading, and fails later
    // at something else.
    if connection.is_readonly(MAIN_DB)? {
        return Err(std::io::Error::from(ErrorKind::PermissionDenied).into());
    }
    connection.busy_timeout(Duration::ZERO)?;
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, true)?;
    connection.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    connection.pragma_update(None, "foreign_keys", true)?;
    // The core's rule for what a name looks like, for the tables to keep it.
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    // A name some other program wrote that is not UTF-8 is read as well as it
    // can be: one bad row must not keep the file from opening.
    connection.create_scalar_function("looks_like", 1, flags, |context| {
        Ok(match context.get_raw(0) {
            ValueRef::Text(name) => Some(looks_like(&String::from_utf8_lossy(name))),
            _ => None,
        })
    })?;
    // Each statement is prepared once, for as long as the file is open.
    let statements = sql::ALL.len()
        + member::statement::ALL.len()
        + agent::statement::ALL.len()
        + home::statement::ALL.len();
    connection.set_prepared_statement_cache_capacity(statements);
    Ok(connection)
}

/// The version of the tables, or `None` for a file that holds nothing.
fn version(connection: &Connection) -> Result<Option<i64>, StoreError> {
    let pragma = |name| connection.pragma_query_value(None, name, |row| row.get::<_, i64>(0));
    let (application, version) = (pragma("application_id")?, pragma("user_version")?);
    if application == APPLICATION_ID {
        return Ok(Some(version));
    }
    let tables: i64 =
        connection.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |row| row.get(0))?;
    if (application, version, tables) != (0, 0, 0) {
        return Err(StoreError::NotATeamStore);
    }
    Ok(None)
}

/// Makes a file known to be ours one this store writes to.
///
/// What was answered stays written when the computer loses power. A log
/// that lost its newest entries would number new ones the same, and a
/// watcher that had seen the lost ones would pass over them. Where a row is
/// taken out of a page, the page is written without it ([`forget`]).
fn take(connection: &Connection, path: &Path) -> Result<(), StoreError> {
    keep_private(path)?;
    connection.set_db_config(DbConfig::SQLITE_DBCONFIG_NO_CKPT_ON_CLOSE, false)?;
    connection.pragma_update(None, "secure_delete", true)?;
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "FULL")?;
    // On macOS a plain sync leaves the data in the drive's own cache.
    connection.pragma_update(None, "fullfsync", true)?;
    Ok(())
}

/// Writes what was stored so far into the file itself and empties what
/// stood beside it. Until then, text that was deleted or replaced is still
/// in one of the two. Only this connection has the file, so nothing holds
/// this up.
///
/// It does not reach everything. When SQLite moves rows between pages, a
/// copy of one can stay in the unused part of a page, where nothing reads it
/// and deleting the row does not clear it. That is rare, and only rewriting
/// the whole file (`VACUUM`) removes it.
pub(crate) fn forget(connection: &Connection) -> Result<(), StoreError> {
    Ok(connection.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?)
}

/// Brings the tables from `version` to the newest, with `then` in the same
/// transaction: a file is at one version, whole, or at the one before. When
/// `then` says no, the file stays as it was.
///
/// A step may make a table again that others refer to. SQLite does that with
/// references unchecked, and cannot stop checking them inside a transaction.
/// So they are not checked while the steps run, and all of them are checked
/// before anything is kept.
fn migrate<T, No>(
    connection: &mut Connection,
    version: i64,
    then: impl FnOnce(&Connection) -> Result<Result<T, No>, StoreError>,
) -> Result<Result<T, No>, StoreError> {
    connection.pragma_update(None, "foreign_keys", false)?;
    let migrated = migrate_unchecked(connection, version, then);
    connection.pragma_update(None, "foreign_keys", true)?;
    migrated
}

fn migrate_unchecked<T, No>(
    connection: &mut Connection,
    version: i64,
    then: impl FnOnce(&Connection) -> Result<Result<T, No>, StoreError>,
) -> Result<Result<T, No>, StoreError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for step in MIGRATIONS.iter().skip(version as usize) {
        transaction.execute_batch(step)?;
    }
    transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
    transaction.pragma_update(None, "user_version", MIGRATIONS.len() as i64)?;
    let made = then(&transaction)?;
    let check = "PRAGMA foreign_key_check";
    let broken = transaction.query_row(check, [], |row| row.get::<_, String>(0));
    match broken.optional()? {
        Some(table) => return Err(StoreError::corrupt("a reference", table)),
        None if made.is_ok() => transaction.commit()?,
        None => {}
    }
    Ok(made)
}
