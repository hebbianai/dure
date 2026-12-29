use dure_app::{
    AgentInteractionProfileV1, DomainStoreErrorV1, DomainStoreFuture, ProviderIdV1,
    ProviderRecoveryAccountV1, ProviderRecoveryPolicyPutV1, ProviderRecoveryPolicyV1,
    ProviderRecoveryStore,
};
use sqlx::{Row, SqliteConnection};

use crate::SqliteDomainStore;
use crate::error::{map_sqlx, serialization};
use crate::provider_credential_profiles::RegisteredAccounts;

pub(crate) const CREATE_POLICIES: &str = r#"
CREATE TABLE IF NOT EXISTS provider_recovery_policies (
    provider_id TEXT PRIMARY KEY,
    record_json TEXT NOT NULL
)
"#;
pub(crate) const CREATE_MUTATIONS: &str = r#"
CREATE TABLE IF NOT EXISTS provider_recovery_mutations (
    provider_id TEXT NOT NULL,
    idempotency_key TEXT NOT NULL,
    request_json TEXT NOT NULL,
    record_json TEXT NOT NULL,
    PRIMARY KEY (provider_id, idempotency_key)
)
"#;

fn encode<T: serde::Serialize>(value: &T) -> Result<String, DomainStoreErrorV1> {
    serde_json::to_string(value).map_err(|error| serialization("provider recovery", error))
}

fn decode(source: &str) -> Result<ProviderRecoveryPolicyV1, DomainStoreErrorV1> {
    serde_json::from_str(source).map_err(|error| serialization("provider recovery", error))
}

pub(crate) async fn read_on(
    connection: &mut SqliteConnection,
    provider_id: &ProviderIdV1,
) -> Result<Option<ProviderRecoveryPolicyV1>, DomainStoreErrorV1> {
    sqlx::query_scalar::<_, String>(
        "SELECT record_json FROM provider_recovery_policies WHERE provider_id = ?1",
    )
    .bind(provider_id.as_str())
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_provider_recovery_policy", error))?
    .map(|source| decode(&source))
    .transpose()
}

/// The accounts an Agent of `policy`'s provider in this view may go on with
/// once none of its own is open, by provider in the order a person allowed them: the
/// ones named, then those the other provider's own policy switches between.
pub(crate) async fn go_on_accounts_on(
    connection: &mut SqliteConnection,
    policy: &ProviderRecoveryPolicyV1,
    view: AgentInteractionProfileV1,
) -> Result<Vec<Vec<ProviderRecoveryAccountV1>>, DomainStoreErrorV1> {
    let mut providers: Vec<Vec<ProviderRecoveryAccountV1>> = Vec::new();
    for named in policy.goes_on_with(view) {
        let provider_id = &named.profile.provider_id;
        match providers
            .iter_mut()
            .find(|accounts| &accounts[0].profile.provider_id == provider_id)
        {
            Some(accounts) => accounts.push(named.clone()),
            None => providers.push(vec![named.clone()]),
        }
    }
    for accounts in &mut providers {
        let provider_id = accounts[0].profile.provider_id.clone();
        let own = read_on(connection, &provider_id).await?;
        let registered = RegisteredAccounts::read_on(connection, &provider_id)
            .await?
            .profiles(&provider_id);
        for account in own
            .filter(|own| own.enabled)
            .into_iter()
            .flat_map(|own| own.accounts)
        {
            if accounts
                .iter()
                .all(|named| named.profile != account.profile)
            {
                accounts.push(account);
            }
        }
        // An account ID listed for the login it had before and for the one it
        // has now counts as the one it has now.
        let now: Vec<_> = accounts
            .iter()
            .filter(|account| registered.contains(&account.profile))
            .map(|account| account.profile.reference_id.clone())
            .collect();
        accounts.retain(|account| {
            registered.contains(&account.profile) || !now.contains(&account.profile.reference_id)
        });
    }
    Ok(providers)
}

/// Names `to` where `accounts` name the provider's account ID `from`, once.
fn re_point(
    accounts: &mut Vec<ProviderRecoveryAccountV1>,
    provider_id: &ProviderIdV1,
    from: &str,
    to: &str,
) {
    let names = |account: &ProviderRecoveryAccountV1, id: &str| {
        &account.profile.provider_id == provider_id && account.profile.reference_id == id
    };
    if accounts.iter().any(|account| names(account, to)) {
        accounts.retain(|account| !names(account, from));
    } else {
        for account in accounts {
            if names(account, from) {
                to.clone_into(&mut account.profile.reference_id);
            }
        }
    }
}

/// Names `to` where a recovery policy names the provider's account ID
/// `from`, which was forgotten while its folder stays under `to`: in the
/// provider's own account list and groups, and among the accounts another
/// provider's Agents may go on with, each naming the folder once. A changed
/// policy takes the next revision, so a client that read the old one reads
/// it again before it writes (#3202).
pub(crate) async fn re_point_account_on(
    connection: &mut SqliteConnection,
    provider_id: &ProviderIdV1,
    from: &str,
    to: &str,
) -> Result<(), DomainStoreErrorV1> {
    let policies =
        sqlx::query_scalar::<_, String>("SELECT record_json FROM provider_recovery_policies")
            .fetch_all(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_provider_recovery_policies", error))?;
    for source in policies {
        re_point_policy_on(connection, &decode(&source)?, provider_id, from, to).await?;
    }
    Ok(())
}

async fn re_point_policy_on(
    connection: &mut SqliteConnection,
    read: &ProviderRecoveryPolicyV1,
    provider_id: &ProviderIdV1,
    from: &str,
    to: &str,
) -> Result<(), DomainStoreErrorV1> {
    let mut policy = read.clone();
    re_point(&mut policy.accounts, provider_id, from, to);
    re_point(&mut policy.go_on_with, provider_id, from, to);
    re_point(&mut policy.terminals_go_on_with, provider_id, from, to);
    // A group names accounts of its policy's own provider only.
    let own = &policy.provider_id == provider_id;
    for group in policy.groups.iter_mut().filter(|_| own) {
        let mut named = Vec::with_capacity(group.accounts.len());
        for account in group.accounts.drain(..) {
            let account = if account == from {
                to.to_owned()
            } else {
                account
            };
            if !named.contains(&account) {
                named.push(account);
            }
        }
        group.accounts = named;
    }
    if &policy == read {
        return Ok(());
    }
    policy.revision =
        policy
            .revision
            .checked_add(1)
            .ok_or_else(|| DomainStoreErrorV1::InvalidRecord {
                field: "revision",
                reason: "recovery policy revision exhausted".into(),
            })?;
    sqlx::query("UPDATE provider_recovery_policies SET record_json = ?2 WHERE provider_id = ?1")
        .bind(policy.provider_id.as_str())
        .bind(encode(&policy)?)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("re_point_provider_recovery_policy", error))?;
    Ok(())
}

async fn put_on(
    connection: &mut SqliteConnection,
    request: &ProviderRecoveryPolicyPutV1,
    observed_at_ms: i64,
) -> Result<ProviderRecoveryPolicyV1, DomainStoreErrorV1> {
    let source = encode(request)?;
    if let Some(row) = sqlx::query(
        "SELECT request_json, record_json FROM provider_recovery_mutations \
         WHERE provider_id = ?1 AND idempotency_key = ?2",
    )
    .bind(request.provider_id.as_str())
    .bind(&request.idempotency_key)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_provider_recovery_mutation", error))?
    {
        if row.get::<String, _>("request_json") != source {
            return Err(DomainStoreErrorV1::IdempotencyConflict {
                reason: "recovery policy request key has different input".into(),
            });
        }
        return decode(&row.get::<String, _>("record_json"));
    }
    let current = read_on(connection, &request.provider_id).await?;
    if current.as_ref().map_or(0, |policy| policy.revision) != request.expected_revision {
        return Err(DomainStoreErrorV1::IdentityConflict {
            entity: "provider_recovery_policy",
            id: request.provider_id.as_str().to_owned(),
            reason: "recovery policy revision changed".into(),
        });
    }
    // Either switch activates recovery, and so do the providers an Agent may
    // go on with; turning one on while another stays on keeps the original
    // activation, so no older failure becomes eligible. Going on elsewhere
    // covers Chats alone, so a switch turned on beside it starts anew.
    let go_on_with = match (&request.go_on_with, &current) {
        (Some(accounts), _) => accounts.clone(),
        (None, Some(policy)) => policy.go_on_with.clone(),
        (None, None) => Vec::new(),
    };
    // The terminals' list has a start of its own, so that allowing it moves no
    // terminal Agent that stopped before.
    let terminals_go_on_with = match (&request.terminals_go_on_with, &current) {
        (Some(accounts), _) => accounts.clone(),
        (None, Some(policy)) if !request.go_on_with.as_ref().is_some_and(Vec::is_empty) => policy
            .terminals_go_on_with
            .iter()
            .filter(|account| {
                let named = |list: &[ProviderRecoveryAccountV1]| {
                    list.iter().any(|named| {
                        named.profile.provider_id == account.profile.provider_id
                            && named.profile.reference_id == account.profile.reference_id
                    })
                };
                !named(&policy.go_on_with) || named(&go_on_with)
            })
            .cloned()
            .collect(),
        (None, _) => Vec::new(),
    };
    let terminals_go_on_since_ms = (!terminals_go_on_with.is_empty()).then(|| {
        current
            .as_ref()
            .and_then(|policy| policy.terminals_go_on_since_ms)
            .unwrap_or(observed_at_ms)
    });
    let switches = request.enabled || request.continue_after_reset;
    let activated_at_ms = (switches || !go_on_with.is_empty()).then(|| {
        current
            .as_ref()
            .filter(|policy| {
                policy.enabled
                    || policy.continue_after_reset
                    || (!switches && !policy.go_on_with.is_empty())
            })
            .and_then(|policy| policy.activated_at_ms)
            .unwrap_or(observed_at_ms)
    });
    let revision = request.expected_revision.checked_add(1).ok_or_else(|| {
        DomainStoreErrorV1::InvalidRecord {
            field: "expectedRevision",
            reason: "recovery policy revision exhausted".into(),
        }
    })?;
    let record = ProviderRecoveryPolicyV1 {
        schema_version: 1,
        provider_id: request.provider_id.clone(),
        revision,
        enabled: request.enabled,
        accounts: request.accounts.clone(),
        continue_after_reset: request.continue_after_reset,
        groups: request.groups.clone(),
        go_on_with,
        terminals_go_on_with,
        terminals_go_on_since_ms,
        activated_at_ms,
        updated_at_ms: observed_at_ms,
    };
    let encoded = encode(&record)?;
    sqlx::query(
        "INSERT INTO provider_recovery_policies (provider_id, record_json) VALUES (?1, ?2) \
         ON CONFLICT(provider_id) DO UPDATE SET record_json = excluded.record_json",
    )
    .bind(request.provider_id.as_str())
    .bind(&encoded)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("write_provider_recovery_policy", error))?;
    sqlx::query(
        "INSERT INTO provider_recovery_mutations \
         (provider_id, idempotency_key, request_json, record_json) VALUES (?1, ?2, ?3, ?4)",
    )
    .bind(request.provider_id.as_str())
    .bind(&request.idempotency_key)
    .bind(source)
    .bind(encoded)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("write_provider_recovery_mutation", error))?;
    Ok(record)
}

impl SqliteDomainStore {
    /// See `go_on_accounts_on`.
    pub async fn go_on_accounts(
        &self,
        policy: &ProviderRecoveryPolicyV1,
        view: AgentInteractionProfileV1,
    ) -> Result<Vec<Vec<ProviderRecoveryAccountV1>>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("read_go_on_accounts", error))?;
        go_on_accounts_on(&mut connection, policy, view).await
    }
}

impl ProviderRecoveryStore for SqliteDomainStore {
    fn provider_recovery_policy<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
    ) -> DomainStoreFuture<'a, Option<ProviderRecoveryPolicyV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_provider_recovery_policy", error))?;
            read_on(&mut connection, provider_id).await
        })
    }

    fn put_provider_recovery_policy<'a>(
        &'a self,
        request: &'a ProviderRecoveryPolicyPutV1,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, ProviderRecoveryPolicyV1> {
        Box::pin(async move {
            request.validate()?;
            if observed_at_ms < 0 {
                return Err(DomainStoreErrorV1::InvalidRecord {
                    field: "observedAtMs",
                    reason: "must be nonnegative".into(),
                });
            }
            let mut transaction = self
                .pool
                .begin_with("BEGIN IMMEDIATE")
                .await
                .map_err(|error| map_sqlx("put_provider_recovery_policy", error))?;
            let record = put_on(&mut transaction, request, observed_at_ms).await?;
            transaction
                .commit()
                .await
                .map_err(|error| map_sqlx("put_provider_recovery_policy", error))?;
            Ok(record)
        })
    }

    fn observe_provider_recovery_usage<'a>(
        &'a self,
        observation: &'a dure_app::ProviderRecoveryUsageV1,
    ) -> DomainStoreFuture<'a, ()> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("observe_provider_recovery_usage", error))?;
            crate::provider_recovery_usage::observe_on(&mut connection, observation).await
        })
    }

    fn provider_recovery_signed_out<'a>(
        &'a self,
        provider_id: &'a dure_app::ProviderIdV1,
    ) -> DomainStoreFuture<'a, Vec<dure_app::ProviderRecoverySignedOutV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_provider_recovery_signed_out", error))?;
            crate::provider_recovery_usage::signed_out_on(&mut connection, provider_id).await
        })
    }

    fn provider_recovery_exhausted<'a>(
        &'a self,
        provider_id: &'a dure_app::ProviderIdV1,
        observed_at_ms: Option<i64>,
    ) -> DomainStoreFuture<'a, Vec<dure_app::ProviderCredentialProfileV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_provider_recovery_exhausted", error))?;
            crate::provider_recovery_usage::exhausted_on(
                &mut connection,
                provider_id,
                observed_at_ms,
            )
            .await
        })
    }

    fn provider_recovery_agent_ran<'a>(
        &'a self,
        provider_id: &'a dure_app::ProviderIdV1,
    ) -> DomainStoreFuture<'a, Vec<dure_app::ProviderCredentialProfileV1>> {
        Box::pin(async move {
            let mut connection = self
                .pool
                .acquire()
                .await
                .map_err(|error| map_sqlx("read_provider_recovery_agent_ran", error))?;
            let ran =
                crate::provider_recovery_usage::ran_logins_on(&mut connection, provider_id).await?;
            drop(connection);
            Ok(
                crate::provider_credential_profiles::profiles(&self.pool, provider_id)
                    .await?
                    .into_iter()
                    .filter(|profile| ran.contains(profile))
                    .collect(),
            )
        })
    }
}
