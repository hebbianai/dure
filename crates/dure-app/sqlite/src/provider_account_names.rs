//! What people call each registered login (#2659), one row per profile
//! directory a person named (`dure_app::ProviderAccountNameV1`). Every ID
//! registered for the directory has its name, and the row goes when the
//! directory's registration does.

use dure_app::{
    DomainStoreErrorV1, ProviderAccountNameInputV1, ProviderAccountNameV1, ProviderAccountRenameV1,
    ProviderIdV1,
};
use sqlx::{Row, SqliteConnection};

use crate::SqliteDomainStore;
use crate::error::map_sqlx;
use crate::provider_credential_profiles::profile_on;

/// What `--account` takes for the provider's own login.
const DEFAULT_ACCOUNT: &str = "default";

pub(crate) const CREATE_NAMES: &str = r#"
CREATE TABLE IF NOT EXISTS provider_credential_profile_names (
    provider_id TEXT NOT NULL,
    profile_directory_name TEXT NOT NULL,
    name TEXT NOT NULL CHECK (length(name) > 0),
    name_key TEXT NOT NULL CHECK (length(name_key) > 0),
    PRIMARY KEY (provider_id, profile_directory_name),
    UNIQUE (provider_id, name_key),
    FOREIGN KEY (provider_id, profile_directory_name)
        REFERENCES provider_credential_profiles(provider_id, profile_directory_name)
        ON DELETE CASCADE
)
"#;

pub(crate) async fn read_on(
    connection: &mut SqliteConnection,
    provider_id: &ProviderIdV1,
) -> Result<Vec<ProviderAccountNameV1>, DomainStoreErrorV1> {
    sqlx::query(
        "SELECT p.credential_generation, n.name \
        FROM provider_credential_profile_names n \
        JOIN provider_credential_profiles p \
          ON p.provider_id = n.provider_id \
         AND p.profile_directory_name = n.profile_directory_name \
        WHERE n.provider_id = ?1 ORDER BY n.name_key",
    )
    .bind(provider_id.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_provider_account_names", error))?
    .iter()
    .map(|row| {
        Ok(ProviderAccountNameV1 {
            credential_generation: row.get("credential_generation"),
            name: row.get("name"),
        })
    })
    .collect()
}

impl SqliteDomainStore {
    /// The provider's named logins, each by its current credential
    /// generation.
    pub async fn provider_account_names(
        &self,
        provider_id: &ProviderIdV1,
    ) -> Result<Vec<ProviderAccountNameV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_provider_account_names", error))?;
        read_on(&mut connection, provider_id).await
    }

    /// Names the login registered under `reference_id`, any of its IDs. A
    /// name another login of the provider has, in any case, is refused, and
    /// so is one that already selects something else for `--account`.
    pub async fn rename_provider_account(
        &self,
        provider_id: &ProviderIdV1,
        reference_id: &str,
        name: &ProviderAccountNameInputV1,
    ) -> Result<ProviderAccountRenameV1, DomainStoreErrorV1> {
        const OPERATION: &str = "rename_provider_account";
        let mut transaction = self.begin_immediate_with_retry(OPERATION).await?;
        let Some(registration) = profile_on(&mut transaction, provider_id, reference_id).await?
        else {
            return Ok(ProviderAccountRenameV1::Unregistered);
        };
        let directory = registration.profile_directory_name.as_str();
        // `--account` takes an ID, an alias or a folder name before a name,
        // and `default` for the provider's own login: such a name would
        // select another login, or none for this one.
        if name.key() == DEFAULT_ACCOUNT {
            return Ok(ProviderAccountRenameV1::Taken);
        }
        let selects_another: Option<i64> = sqlx::query_scalar(
            "SELECT 1 FROM provider_credential_profiles \
            WHERE provider_id = ?1 AND profile_directory_name <> ?2 \
              AND (lower(reference_id) = ?3 OR lower(profile_directory_name) = ?3) \
            UNION ALL \
            SELECT 1 FROM provider_credential_profile_aliases a \
            JOIN provider_credential_profiles p \
              ON p.provider_id = a.provider_id AND p.reference_id = a.canonical_reference_id \
            WHERE a.provider_id = ?1 AND p.profile_directory_name <> ?2 \
              AND lower(a.reference_id) = ?3 \
            LIMIT 1",
        )
        .bind(provider_id.as_str())
        .bind(directory)
        .bind(name.key())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| map_sqlx(OPERATION, error))?;
        if selects_another.is_some() {
            return Ok(ProviderAccountRenameV1::Taken);
        }
        let holder: Option<String> = sqlx::query_scalar(
            "SELECT profile_directory_name FROM provider_credential_profile_names \
            WHERE provider_id = ?1 AND name_key = ?2",
        )
        .bind(provider_id.as_str())
        .bind(name.key())
        .fetch_optional(&mut *transaction)
        .await
        .map_err(|error| map_sqlx(OPERATION, error))?;
        if holder.is_some_and(|holder| holder != directory) {
            return Ok(ProviderAccountRenameV1::Taken);
        }
        sqlx::query(
            "INSERT INTO provider_credential_profile_names \
            (provider_id, profile_directory_name, name, name_key) VALUES (?1, ?2, ?3, ?4) \
            ON CONFLICT(provider_id, profile_directory_name) \
            DO UPDATE SET name = excluded.name, name_key = excluded.name_key",
        )
        .bind(provider_id.as_str())
        .bind(directory)
        .bind(name.as_str())
        .bind(name.key())
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx(OPERATION, error))?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        Ok(ProviderAccountRenameV1::Renamed(ProviderAccountNameV1 {
            credential_generation: registration.profile.credential_generation,
            name: name.as_str().to_owned(),
        }))
    }

    /// Forgets the name of the login registered under `reference_id`, any
    /// of its IDs, as when the app no longer lists that account: the name
    /// no longer selects the login and another login may take it. The login
    /// stays registered. False when no login has the ID.
    pub async fn clear_provider_account_name(
        &self,
        provider_id: &ProviderIdV1,
        reference_id: &str,
    ) -> Result<bool, DomainStoreErrorV1> {
        const OPERATION: &str = "clear_provider_account_name";
        let mut transaction = self.begin_immediate_with_retry(OPERATION).await?;
        let Some(registration) = profile_on(&mut transaction, provider_id, reference_id).await?
        else {
            return Ok(false);
        };
        sqlx::query(
            "DELETE FROM provider_credential_profile_names \
            WHERE provider_id = ?1 AND profile_directory_name = ?2",
        )
        .bind(provider_id.as_str())
        .bind(registration.profile_directory_name.as_str())
        .execute(&mut *transaction)
        .await
        .map_err(|error| map_sqlx(OPERATION, error))?;
        transaction
            .commit()
            .await
            .map_err(|error| map_sqlx(OPERATION, error))?;
        Ok(true)
    }
}

#[cfg(test)]
#[path = "provider_account_name_tests.rs"]
mod tests;
