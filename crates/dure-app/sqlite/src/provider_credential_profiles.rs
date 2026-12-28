use std::collections::HashMap;

use dure_app::{
    AgentExecutionProfileV1, DomainStoreErrorV1, ProviderCredentialProfileDirectoryNameV1,
    ProviderCredentialProfileRegistrationV1, ProviderCredentialProfileV1, ProviderIdV1,
};
use sqlx::{AssertSqlSafe, Row, SqliteConnection, SqlitePool};

use crate::error::{corrupt_identifier, corrupt_row, identity_conflict, map_sqlx, storage};
use crate::schema::{begin_immediate, finish_transaction};

// Client-local account IDs can name the same backend profile. Keep a single
// private directory/generation owner and project each admitted public reference
// from it; aliases never own independent credential generations. Queries embed
// this constant as their only formatted text, so they are audited SQL.
const PROFILE_REFERENCES: &str = r#"
    SELECT p.schema_version, p.provider_id, p.reference_id, p.profile_directory_name,
           p.credential_generation, p.profile_device, p.profile_inode,
           p.reference_id AS canonical_reference_id
    FROM provider_credential_profiles p
    UNION ALL
    SELECT p.schema_version, p.provider_id, a.reference_id, p.profile_directory_name,
           p.credential_generation, p.profile_device, p.profile_inode,
           p.reference_id AS canonical_reference_id
    FROM provider_credential_profile_aliases a
    JOIN provider_credential_profiles p
      ON p.provider_id = a.provider_id AND p.reference_id = a.canonical_reference_id
"#;

pub(crate) async fn register(
    pool: &SqlitePool,
    expected_credential_generation: Option<&str>,
    registration: &ProviderCredentialProfileRegistrationV1,
) -> Result<ProviderCredentialProfileRegistrationV1, DomainStoreErrorV1> {
    registration.validate()?;
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("register_provider_credential_profile", error))?;
    begin_immediate(&mut connection, "register_provider_credential_profile").await?;
    let result = register_on(
        &mut connection,
        expected_credential_generation,
        registration,
    )
    .await;
    finish_transaction(
        &mut connection,
        "register_provider_credential_profile",
        result,
    )
    .await
}

async fn register_on(
    connection: &mut SqliteConnection,
    expected_credential_generation: Option<&str>,
    registration: &ProviderCredentialProfileRegistrationV1,
) -> Result<ProviderCredentialProfileRegistrationV1, DomainStoreErrorV1> {
    if expected_credential_generation.is_none()
        && let Some(reclaimed) = reclaim_folder_named_id_on(connection, registration).await?
    {
        return Ok(reclaimed);
    }
    reject_cross_namespace_launch_reference(connection, registration).await?;
    let existing = profile_on(
        connection,
        &registration.profile.provider_id,
        &registration.profile.reference_id,
    )
    .await?;
    if existing
        .as_ref()
        .map(|registration| registration.profile.credential_generation.as_str())
        != expected_credential_generation
    {
        return Err(identity_conflict(
            "provider_credential_profile",
            &registration.profile.reference_id,
            "credential profile changed after it was observed",
        ));
    }
    if let Some(existing) = existing {
        let canonical_reference: Option<String> = sqlx::query_scalar(
            "SELECT canonical_reference_id FROM provider_credential_profile_aliases WHERE provider_id = ?1 AND reference_id = ?2",
        )
        .bind(registration.profile.provider_id.as_str())
        .bind(&registration.profile.reference_id)
        .fetch_optional(&mut *connection)
        .await
        .map_err(|error| map_sqlx("register_provider_credential_profile", error))?;
        return update_registration_on(
            connection,
            canonical_reference
                .as_deref()
                .unwrap_or(&registration.profile.reference_id),
            &existing,
            registration,
        )
        .await;
    }

    let directory_owner = sqlx::query(
        "SELECT * FROM provider_credential_profiles WHERE provider_id = ?1 AND profile_directory_name = ?2",
    )
    .bind(registration.profile.provider_id.as_str())
    .bind(registration.profile_directory_name.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("register_provider_credential_profile", error))?
    .map(decode)
    .transpose()?;
    if let Some(owner) = directory_owner {
        if owner.profile.credential_generation != registration.profile.credential_generation {
            return Err(identity_conflict(
                "provider_credential_profile",
                &registration.profile.reference_id,
                "an alternate reference must observe the current profile generation",
            ));
        }
        update_registration_on(
            connection,
            &owner.profile.reference_id,
            &owner,
            registration,
        )
        .await?;
        sqlx::query(
            "INSERT INTO provider_credential_profile_aliases (provider_id, reference_id, canonical_reference_id) VALUES (?1, ?2, ?3)",
        )
        .bind(registration.profile.provider_id.as_str())
        .bind(&registration.profile.reference_id)
        .bind(&owner.profile.reference_id)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("register_provider_credential_profile", error))?;
        return Ok(registration.clone());
    }

    sqlx::query(
        r#"
        INSERT INTO provider_credential_profiles (
            schema_version, provider_id, reference_id, profile_directory_name,
            credential_generation, profile_device, profile_inode
        ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
        "#,
    )
    .bind(i64::from(registration.profile.schema_version))
    .bind(registration.profile.provider_id.as_str())
    .bind(&registration.profile.reference_id)
    .bind(registration.profile_directory_name.as_str())
    .bind(&registration.profile.credential_generation)
    .bind(registration.profile_device.to_string())
    .bind(registration.profile_inode.to_string())
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("register_provider_credential_profile", error))?;
    Ok(registration.clone())
}

/// The ID named for its folder, registered again for that folder after it was
/// forgotten and the folder passed to another of its IDs: it becomes the
/// folder's own ID again, and that one an alias, with the folder's
/// generation, device, inode and name kept. A folder-named ID is only ever
/// its folder's own. None when the registration is not that.
async fn reclaim_folder_named_id_on(
    connection: &mut SqliteConnection,
    registration: &ProviderCredentialProfileRegistrationV1,
) -> Result<Option<ProviderCredentialProfileRegistrationV1>, DomainStoreErrorV1> {
    const OPERATION: &str = "register_provider_credential_profile";
    let provider_id = &registration.profile.provider_id;
    let reference_id = &registration.profile.reference_id;
    if reference_id != registration.profile_directory_name.as_str()
        || profile_on(connection, provider_id, reference_id)
            .await?
            .is_some()
    {
        return Ok(None);
    }
    let Some(owner) = sqlx::query(
        "SELECT * FROM provider_credential_profiles WHERE provider_id = ?1 AND profile_directory_name = ?2",
    )
    .bind(provider_id.as_str())
    .bind(registration.profile_directory_name.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx(OPERATION, error))?
    .map(decode)
    .transpose()?
    else {
        return Ok(None);
    };
    if owner.profile.credential_generation != registration.profile.credential_generation {
        return Ok(None);
    }
    let mut aliases = sqlx::query_scalar::<_, String>(
        "SELECT reference_id FROM provider_credential_profile_aliases WHERE provider_id = ?1 AND canonical_reference_id = ?2 ORDER BY reference_id",
    )
    .bind(provider_id.as_str())
    .bind(&owner.profile.reference_id)
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx(OPERATION, error))?;
    aliases.push(owner.profile.reference_id.clone());
    rename_folder_id_on(
        connection,
        OPERATION,
        provider_id,
        &owner.profile.reference_id,
        reference_id,
        &aliases,
    )
    .await?;
    update_registration_on(connection, reference_id, &owner, registration)
        .await
        .map(Some)
}

/// Gives the folder whose own ID is `from` the own ID `to`, with `aliases`
/// as its other IDs. An alias names its folder's own ID, so the aliases go
/// before that ID changes and come back naming `to`.
async fn rename_folder_id_on(
    connection: &mut SqliteConnection,
    operation: &'static str,
    provider_id: &ProviderIdV1,
    from: &str,
    to: &str,
    aliases: &[String],
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "DELETE FROM provider_credential_profile_aliases WHERE provider_id = ?1 AND canonical_reference_id = ?2",
    )
    .bind(provider_id.as_str())
    .bind(from)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx(operation, error))?;
    sqlx::query(
        "UPDATE provider_credential_profiles SET reference_id = ?3 WHERE provider_id = ?1 AND reference_id = ?2",
    )
    .bind(provider_id.as_str())
    .bind(from)
    .bind(to)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx(operation, error))?;
    for alias in aliases {
        sqlx::query(
            "INSERT INTO provider_credential_profile_aliases (provider_id, reference_id, canonical_reference_id) VALUES (?1, ?2, ?3)",
        )
        .bind(provider_id.as_str())
        .bind(alias)
        .bind(to)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx(operation, error))?;
    }
    Ok(())
}

async fn update_registration_on(
    connection: &mut SqliteConnection,
    canonical_reference: &str,
    existing: &ProviderCredentialProfileRegistrationV1,
    registration: &ProviderCredentialProfileRegistrationV1,
) -> Result<ProviderCredentialProfileRegistrationV1, DomainStoreErrorV1> {
    if existing.profile_directory_name != registration.profile_directory_name {
        return Err(identity_conflict(
            "provider_credential_profile",
            &registration.profile.reference_id,
            "credential reference cannot be remapped to another profile directory",
        ));
    }
    let same_generation =
        existing.profile.credential_generation == registration.profile.credential_generation;
    if same_generation {
        if existing.profile_device == registration.profile_device
            && existing.profile_inode == registration.profile_inode
        {
            return Ok(registration.clone());
        }
        sqlx::query(
            r#"
                UPDATE provider_credential_profiles SET
                    profile_device = ?1,
                    profile_inode = ?2
                WHERE provider_id = ?3 AND reference_id = ?4
                "#,
        )
        .bind(registration.profile_device.to_string())
        .bind(registration.profile_inode.to_string())
        .bind(registration.profile.provider_id.as_str())
        .bind(canonical_reference)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("register_provider_credential_profile", error))?;
        return Ok(registration.clone());
    }
    if existing.profile_inode == registration.profile_inode {
        return Err(identity_conflict(
            "provider_credential_profile",
            &registration.profile.reference_id,
            "one profile inode must retain one credential generation across device remounts",
        ));
    }
    sqlx::query(
        r#"
            UPDATE provider_credential_profiles SET
                credential_generation = ?1,
                profile_device = ?2,
                profile_inode = ?3
            WHERE provider_id = ?4 AND reference_id = ?5
            "#,
    )
    .bind(&registration.profile.credential_generation)
    .bind(registration.profile_device.to_string())
    .bind(registration.profile_inode.to_string())
    .bind(registration.profile.provider_id.as_str())
    .bind(canonical_reference)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("register_provider_credential_profile", error))?;
    Ok(registration.clone())
}

async fn reject_cross_namespace_launch_reference(
    connection: &mut SqliteConnection,
    registration: &ProviderCredentialProfileRegistrationV1,
) -> Result<(), DomainStoreErrorV1> {
    let collision = sqlx::query_scalar::<_, String>(AssertSqlSafe(format!(
        r#"
        SELECT reference_id
        FROM ({PROFILE_REFERENCES})
        WHERE provider_id = ?1
          AND reference_id <> ?2
          AND ((reference_id = ?3 AND profile_directory_name <> ?3)
            OR (profile_directory_name = ?2 AND canonical_reference_id <> ?2))
        ORDER BY reference_id
        LIMIT 1
        "#
    )))
    .bind(registration.profile.provider_id.as_str())
    .bind(&registration.profile.reference_id)
    .bind(registration.profile_directory_name.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("register_provider_credential_profile", error))?;
    if collision.is_some() {
        return Err(identity_conflict(
            "provider_credential_profile",
            &registration.profile.reference_id,
            "public and legacy launch-reference namespaces must remain unambiguous",
        ));
    }
    Ok(())
}

/// Deletes the registration of one profile directory and every alias of it,
/// together, and returns how many references that forgot.
pub(crate) async fn unregister_directory(
    pool: &SqlitePool,
    provider_id: &ProviderIdV1,
    profile_directory_name: &ProviderCredentialProfileDirectoryNameV1,
) -> Result<u64, DomainStoreErrorV1> {
    const OPERATION: &str = "unregister_provider_credential_profile_directory";
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx(OPERATION, error))?;
    begin_immediate(&mut connection, OPERATION).await?;
    let result = forget_directory_on(
        &mut connection,
        OPERATION,
        provider_id,
        profile_directory_name.as_str(),
    )
    .await;
    finish_transaction(&mut connection, OPERATION, result).await
}

/// Forgets one account ID and leaves the folder's other IDs registered. An
/// alias goes alone. The folder's own ID hands the folder, with its
/// generation, device, inode and name, to the lowest of its other IDs; the
/// last ID takes the folder's registration and its name along. False when no
/// login has the ID; a folder name is not an ID here.
pub(crate) async fn forget_reference(
    pool: &SqlitePool,
    provider_id: &ProviderIdV1,
    reference_id: &str,
) -> Result<bool, DomainStoreErrorV1> {
    const OPERATION: &str = "forget_provider_credential_profile_reference";
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx(OPERATION, error))?;
    begin_immediate(&mut connection, OPERATION).await?;
    let result = forget_reference_on(&mut connection, OPERATION, provider_id, reference_id).await;
    finish_transaction(&mut connection, OPERATION, result).await
}

async fn forget_reference_on(
    connection: &mut SqliteConnection,
    operation: &'static str,
    provider_id: &ProviderIdV1,
    reference_id: &str,
) -> Result<bool, DomainStoreErrorV1> {
    let owner = sqlx::query_scalar::<_, String>(
        "DELETE FROM provider_credential_profile_aliases WHERE provider_id = ?1 AND reference_id = ?2 RETURNING canonical_reference_id",
    )
    .bind(provider_id.as_str())
    .bind(reference_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx(operation, error))?;
    if let Some(owner) = owner {
        re_point_forgotten_id_on(connection, operation, provider_id, reference_id, &owner).await?;
        return Ok(true);
    }
    let Some(directory) = sqlx::query_scalar::<_, String>(
        "SELECT profile_directory_name FROM provider_credential_profiles WHERE provider_id = ?1 AND reference_id = ?2",
    )
    .bind(provider_id.as_str())
    .bind(reference_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx(operation, error))?
    else {
        return Ok(false);
    };
    let others = sqlx::query_scalar::<_, String>(
        "SELECT reference_id FROM provider_credential_profile_aliases WHERE provider_id = ?1 AND canonical_reference_id = ?2 ORDER BY reference_id",
    )
    .bind(provider_id.as_str())
    .bind(reference_id)
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx(operation, error))?;
    let Some((heir, others)) = others.split_first() else {
        forget_directory_on(connection, operation, provider_id, &directory).await?;
        return Ok(true);
    };
    // Registration keeps every alias ID apart from every folder's name, so
    // the heir keeps the two launch-reference namespaces apart as the
    // folder's own ID did.
    rename_folder_id_on(
        connection,
        operation,
        provider_id,
        reference_id,
        heir,
        others,
    )
    .await?;
    re_point_forgotten_id_on(connection, operation, provider_id, reference_id, heir).await?;
    Ok(true)
}

/// Re-points what the store keeps under the forgotten account ID `from` to
/// `to`, an ID its folder keeps, in the forget's transaction (#3202): the
/// account each app selected and the recovery policy's accounts and groups.
/// Everything else the store keeps of a login reads the same through every
/// ID it has left: its name is kept by folder, its usage readings and
/// exclusions are read by its generation, and an Agent's binding keeps the
/// ID it launched with and finds its folder by that generation.
async fn re_point_forgotten_id_on(
    connection: &mut SqliteConnection,
    operation: &'static str,
    provider_id: &ProviderIdV1,
    from: &str,
    to: &str,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query(
        "UPDATE app_selected_accounts SET reference_id = ?3 WHERE provider_id = ?1 AND reference_id = ?2",
    )
    .bind(provider_id.as_str())
    .bind(from)
    .bind(to)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx(operation, error))?;
    crate::provider_recovery::re_point_account_on(connection, provider_id, from, to).await
}

/// Deletes one folder's registration with every ID of it, and its name with
/// it, and says how many IDs that forgot.
async fn forget_directory_on(
    connection: &mut SqliteConnection,
    operation: &'static str,
    provider_id: &ProviderIdV1,
    profile_directory_name: &str,
) -> Result<u64, DomainStoreErrorV1> {
    let aliases = sqlx::query(
        "DELETE FROM provider_credential_profile_aliases WHERE provider_id = ?1 AND canonical_reference_id IN (SELECT reference_id FROM provider_credential_profiles WHERE provider_id = ?1 AND profile_directory_name = ?2)",
    )
    .bind(provider_id.as_str())
    .bind(profile_directory_name)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx(operation, error))?
    .rows_affected();
    let profiles = sqlx::query(
        "DELETE FROM provider_credential_profiles WHERE provider_id = ?1 AND profile_directory_name = ?2",
    )
    .bind(provider_id.as_str())
    .bind(profile_directory_name)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx(operation, error))?
    .rows_affected();
    Ok(aliases + profiles)
}

pub(crate) async fn profiles(
    pool: &SqlitePool,
    provider_id: &ProviderIdV1,
) -> Result<Vec<ProviderCredentialProfileV1>, DomainStoreErrorV1> {
    sqlx::query(AssertSqlSafe(format!(
        "SELECT * FROM ({PROFILE_REFERENCES}) WHERE provider_id = ?1 ORDER BY reference_id"
    )))
    .bind(provider_id.as_str())
    .fetch_all(pool)
    .await
    .map_err(|error| map_sqlx("list_provider_credential_profiles", error))?
    .into_iter()
    .map(|row| decode(row).map(|registration| registration.profile))
    .collect()
}

pub(crate) async fn profile(
    pool: &SqlitePool,
    provider_id: &ProviderIdV1,
    reference_id: &str,
) -> Result<Option<ProviderCredentialProfileRegistrationV1>, DomainStoreErrorV1> {
    let mut connection = pool
        .acquire()
        .await
        .map_err(|error| map_sqlx("read_provider_credential_profile", error))?;
    profile_on(&mut connection, provider_id, reference_id).await
}

pub(crate) async fn profile_for_launch_reference(
    pool: &SqlitePool,
    provider_id: &ProviderIdV1,
    launch_reference: &str,
) -> Result<Option<ProviderCredentialProfileRegistrationV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(
        AssertSqlSafe(format!(r#"
        SELECT schema_version, provider_id, reference_id, profile_directory_name,
               credential_generation, profile_device, profile_inode
        FROM ({PROFILE_REFERENCES})
        WHERE provider_id = ?1
          AND (reference_id = ?2 OR (reference_id = canonical_reference_id AND profile_directory_name = ?2))
        "#)),
    )
    .bind(provider_id.as_str())
    .bind(launch_reference)
    .fetch_all(pool)
    .await
    .map_err(|error| map_sqlx("read_provider_credential_profile_launch_reference", error))?;
    if rows.len() > 1 {
        return Err(identity_conflict(
            "provider_credential_profile",
            provider_id.as_str(),
            "launch reference is ambiguous",
        ));
    }
    rows.into_iter().next().map(decode).transpose()
}

/// The login a stored execution profile names, with the credential generation
/// its registered account has now. A terminal Agent's selection can carry the
/// account ID alone, and the IDs of one login share only its generation, so
/// what compares or records an Agent's login takes this, never the stored
/// profile.
pub(crate) struct RegisteredLogin(AgentExecutionProfileV1);

impl RegisteredLogin {
    /// For one Agent; a reader of many asks one `RegisteredAccounts`.
    pub(crate) async fn read_on(
        connection: &mut SqliteConnection,
        provider_id: &ProviderIdV1,
        stored: &AgentExecutionProfileV1,
    ) -> Result<Self, DomainStoreErrorV1> {
        Ok(RegisteredAccounts::read_on(connection, provider_id)
            .await?
            .login(stored))
    }

    pub(crate) fn profile(&self) -> &AgentExecutionProfileV1 {
        &self.0
    }
}

/// The credential generation of each account ID registered for a provider,
/// read once for every login asked about.
#[derive(Default)]
pub(crate) struct RegisteredAccounts(HashMap<String, String>);

impl RegisteredAccounts {
    pub(crate) async fn read_on(
        connection: &mut SqliteConnection,
        provider_id: &ProviderIdV1,
    ) -> Result<Self, DomainStoreErrorV1> {
        let generations = sqlx::query_as::<_, (String, String)>(AssertSqlSafe(format!(
            "SELECT reference_id, credential_generation FROM ({PROFILE_REFERENCES}) \
             WHERE provider_id = ?1"
        )))
        .bind(provider_id.as_str())
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_registered_accounts", error))?;
        Ok(Self(generations.into_iter().collect()))
    }

    /// A generation `stored` names stays: its account may have another now.
    pub(crate) fn login(&self, stored: &AgentExecutionProfileV1) -> RegisteredLogin {
        RegisteredLogin(stored.claiming(|reference_id| self.0.get(reference_id).cloned()))
    }

    /// Every registered profile for `provider_id`, for alias-aware group checks.
    pub(crate) fn profiles(&self, provider_id: &ProviderIdV1) -> Vec<ProviderCredentialProfileV1> {
        self.0
            .iter()
            .map(
                |(reference_id, credential_generation)| ProviderCredentialProfileV1 {
                    schema_version: 1,
                    provider_id: provider_id.clone(),
                    reference_id: reference_id.clone(),
                    credential_generation: credential_generation.clone(),
                },
            )
            .collect()
    }
}

pub(crate) async fn profile_on(
    connection: &mut SqliteConnection,
    provider_id: &ProviderIdV1,
    reference_id: &str,
) -> Result<Option<ProviderCredentialProfileRegistrationV1>, DomainStoreErrorV1> {
    let row = sqlx::query(AssertSqlSafe(format!(
        r#"
        SELECT schema_version, provider_id, reference_id, profile_directory_name,
               credential_generation, profile_device, profile_inode
        FROM ({PROFILE_REFERENCES})
        WHERE provider_id = ?1 AND reference_id = ?2
        "#
    )))
    .bind(provider_id.as_str())
    .bind(reference_id)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_provider_credential_profile", error))?;
    row.map(decode).transpose()
}

fn decode(
    row: sqlx::sqlite::SqliteRow,
) -> Result<ProviderCredentialProfileRegistrationV1, DomainStoreErrorV1> {
    let schema_version = row
        .try_get::<i64, _>("schema_version")
        .map_err(|error| corrupt_row("provider_credential_profiles", error))?
        .try_into()
        .map_err(|_| storage("corrupt_row", "credential profile schema is out of range"))?;
    let provider_id = row
        .try_get::<String, _>("provider_id")
        .map_err(|error| corrupt_row("provider_credential_profiles", error))?;
    let provider_id =
        ProviderIdV1::new(provider_id).map_err(|error| corrupt_identifier("provider_id", error))?;
    let profile_device = decimal_u64(&row, "profile_device")?;
    let profile_inode = decimal_u64(&row, "profile_inode")?;
    let profile_directory_name = ProviderCredentialProfileDirectoryNameV1::new(
        &provider_id,
        row.try_get::<String, _>("profile_directory_name")
            .map_err(|error| corrupt_row("provider_credential_profiles", error))?,
    )
    .map_err(|error| {
        storage(
            "corrupt_provider_credential_profile",
            format!("stored credential profile directory is invalid: {error}"),
        )
    })?;
    let registration = ProviderCredentialProfileRegistrationV1 {
        profile: ProviderCredentialProfileV1 {
            schema_version,
            provider_id,
            reference_id: row
                .try_get("reference_id")
                .map_err(|error| corrupt_row("provider_credential_profiles", error))?,
            credential_generation: row
                .try_get("credential_generation")
                .map_err(|error| corrupt_row("provider_credential_profiles", error))?,
        },
        profile_directory_name,
        profile_device,
        profile_inode,
    };
    registration.validate().map_err(|error| {
        storage(
            "corrupt_provider_credential_profile",
            format!("stored credential profile is invalid: {error}"),
        )
    })?;
    Ok(registration)
}

fn decimal_u64(
    row: &sqlx::sqlite::SqliteRow,
    column: &'static str,
) -> Result<u64, DomainStoreErrorV1> {
    let value: String = row
        .try_get(column)
        .map_err(|error| corrupt_row("provider_credential_profiles", error))?;
    value.parse().map_err(|_| {
        storage(
            "corrupt_provider_credential_profile",
            format!("stored {column} is not an unsigned decimal identity"),
        )
    })
}
