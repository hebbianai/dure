//! Tables that only repeat what an event journal says. Every start folds the
//! journal again and puts such a table right.

use dure_app::DomainStoreErrorV1;
use sqlx::sqlite::SqliteRow;
use sqlx::{FromRow, SqliteConnection};

use crate::error::map_sqlx;

/// Whether `select` reads exactly `rows`, in their order. The start of a
/// backend waits for the rebuild, and nearly always the table is right
/// already: one read then takes the place of deleting and writing every row
/// (#4418). A row that can't be read as an `R` differs.
pub(crate) async fn already_holds<R>(
    connection: &mut SqliteConnection,
    select: &'static str,
    rows: &[R],
    operation: &'static str,
) -> Result<bool, DomainStoreErrorV1>
where
    R: for<'r> FromRow<'r, SqliteRow> + PartialEq,
{
    let stored = sqlx::query(select)
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| map_sqlx(operation, error))?;
    Ok(stored.len() == rows.len()
        && stored
            .iter()
            .zip(rows)
            .all(|(stored, row)| R::from_row(stored).is_ok_and(|stored| stored == *row)))
}
