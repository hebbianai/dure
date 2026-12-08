//! The file an organization is in: whose it is, which form it has, and that
//! only one process has it.

use std::fs::OpenOptions;
use std::io::ErrorKind;
use std::path::Path;
use std::time::Duration;

use dure_team::id::OrgId;
use dure_team::principal::OrganizationFacts;
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};

use crate::error::StoreError;
use crate::row;
use crate::statement as sql;

const FILE: &str = "team.sqlite3";

/// What marks a SQLite file as one of these: `DrTm`.
const APPLICATION_ID: i64 = 0x4472_546d;

/// What takes the file from each version to the next. A new file runs all
/// of them. One that has shipped is never changed: the next change to the
/// tables is another entry.
const MIGRATIONS: &[&str] = &[include_str!("schema.sql")];

/// Makes the file for a new organization. A file that exists but holds
/// nothing is one whose making was interrupted, and is made now.
pub(crate) fn create(
    directory: &Path,
    organization: &OrgId,
    facts: &OrganizationFacts,
) -> Result<Connection, StoreError> {
    let path = directory.join(FILE);
    reserve(&path)?;
    let mut connection = connect(&path)?;
    match version(&connection)? {
        Some(_) => return Err(StoreError::Exists),
        None => prepare(&connection)?,
    }
    migrate(&mut connection, 0, |connection| {
        let values = params![
            organization.as_str(),
            row::name(&facts.kind)?,
            facts.person.as_ref().map(|person| person.as_str()),
        ];
        sql::FOUND_ORGANIZATION.write_one(connection, values)
    })?;
    Ok(connection)
}

/// Opens the file of `organization`, and no other.
pub(crate) fn open(directory: &Path, organization: &OrgId) -> Result<Connection, StoreError> {
    let path = directory.join(FILE);
    if !path.try_exists()? {
        return Err(StoreError::Missing);
    }
    let mut connection = connect(&path)?;
    // Nothing is written before the file is known to be one this build
    // reads.
    let version = version(&connection)?.ok_or(StoreError::Missing)?;
    let known = MIGRATIONS.len() as i64;
    if version > known {
        return Err(StoreError::TooNew {
            found: version,
            known,
        });
    }
    let found: OrgId = sql::PINNED
        .one(&connection, [], row::id)?
        .ok_or(StoreError::Missing)?;
    if &found != organization {
        return Err(StoreError::WrongOrganization { found });
    }
    prepare(&connection)?;
    migrate(&mut connection, version, |_| Ok(()))?;
    Ok(connection)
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

/// Connects to a file that exists, and takes it for this connection alone:
/// an organization has one host, and the host one writer. Whoever else
/// tries is told at once.
fn connect(path: &Path) -> Result<Connection, StoreError> {
    let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let connection = Connection::open_with_flags(path, flags)?;
    connection.busy_timeout(Duration::ZERO)?;
    connection.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
    connection.pragma_update(None, "foreign_keys", true)?;
    // Each statement is prepared once, for as long as the file is open.
    connection.set_prepared_statement_cache_capacity(sql::ALL.len());
    Ok(connection)
}

/// The version of the tables, or `None` for a file that holds nothing.
fn version(connection: &Connection) -> Result<Option<i64>, StoreError> {
    let pragma = |name| connection.pragma_query_value(None, name, |row| row.get::<_, i64>(0));
    if pragma("application_id")? == APPLICATION_ID {
        return Ok(Some(pragma("user_version")?));
    }
    let tables: i64 =
        connection.query_row("SELECT COUNT(*) FROM sqlite_schema", [], |row| row.get(0))?;
    if tables > 0 {
        return Err(StoreError::NotATeamStore);
    }
    Ok(None)
}

/// Says how the file is written: what was answered stays written when the
/// computer loses power. A log that lost its newest entries would number
/// new ones the same, and a watcher that had seen the lost ones would pass
/// over them.
fn prepare(connection: &Connection) -> Result<(), StoreError> {
    connection.pragma_update(None, "journal_mode", "WAL")?;
    connection.pragma_update(None, "synchronous", "FULL")?;
    // On macOS a plain sync leaves the data in the drive's own cache.
    connection.pragma_update(None, "fullfsync", true)?;
    Ok(())
}

/// Brings the tables from `version` to the newest, with `then` in the same
/// transaction: a file is at one version, whole, or at the one before.
fn migrate(
    connection: &mut Connection,
    version: i64,
    then: impl FnOnce(&Connection) -> Result<(), StoreError>,
) -> Result<(), StoreError> {
    let transaction = connection.transaction_with_behavior(TransactionBehavior::Immediate)?;
    for step in MIGRATIONS.iter().skip(version as usize) {
        transaction.execute_batch(step)?;
    }
    transaction.pragma_update(None, "application_id", APPLICATION_ID)?;
    transaction.pragma_update(None, "user_version", MIGRATIONS.len() as i64)?;
    then(&transaction)?;
    Ok(transaction.commit()?)
}
