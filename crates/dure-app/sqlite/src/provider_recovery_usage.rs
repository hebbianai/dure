use std::collections::BTreeSet;

use dure_app::{
    AccountRecoveryCauseV1, AgentExecutionProfileV1, AgentIdV1, AgentSpawnPreviewIntentV1,
    DomainStoreErrorV1, ProviderAccountRoomV1, ProviderAccountWeekV1, ProviderCredentialProfileV1,
    ProviderIdV1, ProviderLaunchRoomV1, ProviderRecoveryAccountV1, ProviderRecoveryPolicyV1,
    ProviderRecoverySignedOutV1, ProviderRecoveryUsageV1,
};
use sqlx::{AssertSqlSafe, Row, SqliteConnection};

use crate::error::map_sqlx;
use crate::provider_credential_profiles::{RegisteredAccounts, RegisteredLogin};

/// One row per account ID and generation. `observed_at_ms` is the latest usage
/// reading; `reported_at_ms` when an Agent last hit the login's limit, and
/// `signed_out_at_ms` when an Agent last found it signed out. A reading newer
/// than either report supersedes it. All of it is about the login, so it is
/// read through `LOGINS`.
pub(crate) const CREATE_USAGE: &str = r#"
CREATE TABLE IF NOT EXISTS provider_recovery_usage (
    provider_id TEXT NOT NULL,
    reference_id TEXT NOT NULL,
    credential_generation TEXT NOT NULL,
    used_percent REAL,
    observed_at_ms INTEGER,
    reported_at_ms INTEGER,
    signed_out_at_ms INTEGER,
    PRIMARY KEY (provider_id, reference_id, credential_generation)
)
"#;

pub(crate) const ADD_SIGNED_OUT: &str =
    "ALTER TABLE provider_recovery_usage ADD COLUMN signed_out_at_ms INTEGER";

pub(crate) async fn observe_on(
    connection: &mut SqliteConnection,
    observation: &ProviderRecoveryUsageV1,
) -> Result<(), DomainStoreErrorV1> {
    observation.profile.validate()?;
    if observation.observed_at_ms < 0
        || observation
            .used_percent
            .is_some_and(|value| !value.is_finite() || !(0.0..=100.0).contains(&value))
    {
        return Err(DomainStoreErrorV1::InvalidRecord {
            field: "usage",
            reason: "usage must have a nonnegative time and a percentage from 0 to 100".into(),
        });
    }
    sqlx::query("INSERT INTO provider_recovery_usage \
        (provider_id, reference_id, credential_generation, used_percent, observed_at_ms) VALUES (?1, ?2, ?3, ?4, ?5) \
        ON CONFLICT(provider_id, reference_id, credential_generation) DO UPDATE SET \
        used_percent = excluded.used_percent, observed_at_ms = excluded.observed_at_ms \
        WHERE provider_recovery_usage.observed_at_ms IS NULL OR excluded.observed_at_ms > provider_recovery_usage.observed_at_ms")
        .bind(observation.profile.provider_id.as_str()).bind(&observation.profile.reference_id)
        .bind(&observation.profile.credential_generation).bind(observation.used_percent)
        .bind(observation.observed_at_ms).execute(&mut *connection).await
        .map_err(|error| map_sqlx("observe_provider_recovery_usage", error))?;
    Ok(())
}

/// Records what an Agent's failure says about the login it ran on: at its
/// limit, or signed out. Recovery then skips that login for every Agent until
/// a newer usage reading supersedes the report. A limit of a provider that
/// limits each group of its models is not the login's, so it is not recorded:
/// the login still has room for the others (#1925).
pub(crate) async fn report_on(
    connection: &mut SqliteConnection,
    provider_id: &ProviderIdV1,
    source: &RegisteredLogin,
    cause: AccountRecoveryCauseV1,
    observed_at_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    let AgentExecutionProfileV1::CredentialReference {
        reference_id,
        credential_generation: Some(generation),
    } = source.profile()
    else {
        return Ok(());
    };
    if cause == AccountRecoveryCauseV1::Limit
        && dure_app::quota_group_providers_v1().any(|provider| provider == provider_id.as_str())
    {
        return Ok(());
    }
    // Column names are fixed by the cause, never by input.
    let column = match cause {
        AccountRecoveryCauseV1::Limit => "reported_at_ms",
        AccountRecoveryCauseV1::SignedOut => "signed_out_at_ms",
    };
    sqlx::query(AssertSqlSafe(format!(
        "INSERT INTO provider_recovery_usage \
        (provider_id, reference_id, credential_generation, {column}) VALUES (?1, ?2, ?3, ?4) \
        ON CONFLICT(provider_id, reference_id, credential_generation) DO UPDATE SET \
        {column} = MAX(COALESCE(provider_recovery_usage.{column}, 0), excluded.{column})"
    )))
    .bind(provider_id.as_str())
    .bind(reference_id)
    .bind(generation)
    .bind(observed_at_ms)
    .execute(&mut *connection)
    .await
    .map_err(|error| map_sqlx("report_provider_recovery_account", error))?;
    Ok(())
}

/// Each recorded account ID with what is known of its login. The IDs of one
/// login share its generation, and an Agent's report can name another of them
/// than the reading that supersedes it.
const LOGINS: &str = "SELECT provider_id, reference_id, credential_generation, \
    FIRST_VALUE(used_percent) OVER login AS used_percent, \
    MAX(observed_at_ms) OVER login AS observed_at_ms, \
    MAX(reported_at_ms) OVER login AS reported_at_ms, \
    MAX(signed_out_at_ms) OVER login AS signed_out_at_ms \
    FROM provider_recovery_usage \
    WINDOW login AS (PARTITION BY provider_id, credential_generation \
    ORDER BY observed_at_ms DESC \
    ROWS BETWEEN UNBOUNDED PRECEDING AND UNBOUNDED FOLLOWING)";

/// A sign-out report stands until a usage reading at or after it, which only
/// a signed-in login produces.
const SIGNED_OUT: &str = "signed_out_at_ms IS NOT NULL AND (observed_at_ms IS NULL OR signed_out_at_ms >= observed_at_ms)";

/// The provider's logins an Agent found signed out that no later reading
/// shows signed in again.
pub(crate) async fn signed_out_on(
    connection: &mut SqliteConnection,
    provider_id: &ProviderIdV1,
) -> Result<Vec<ProviderRecoverySignedOutV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT reference_id, credential_generation, signed_out_at_ms FROM ({LOGINS}) \
        WHERE provider_id = ?1 AND {SIGNED_OUT} ORDER BY reference_id, credential_generation"
    )))
    .bind(provider_id.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_provider_recovery_signed_out", error))?;
    Ok(rows
        .into_iter()
        .map(|row| ProviderRecoverySignedOutV1 {
            profile: ProviderCredentialProfileV1 {
                schema_version: dure_app::PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: provider_id.clone(),
                reference_id: row.get("reference_id"),
                credential_generation: row.get("credential_generation"),
            },
            signed_out_at_ms: row.get("signed_out_at_ms"),
        })
        .collect())
}

/// IDs registered for one profile directory share its credential generation,
/// so they are one login: setting one aside sets aside all of them.
fn same_login(left: &ProviderCredentialProfileV1, right: &ProviderCredentialProfileV1) -> bool {
    left.provider_id == right.provider_id
        && (left.reference_id == right.reference_id
            || left.credential_generation == right.credential_generation)
}

/// The accounts a provider's Agents ran on: each Agent's current runtime
/// selection, and the source of each of its runtime transitions, where an
/// account switch or a recovery move keeps the account it left. A rehost
/// that changed an Agent's account, and an Agent removed since, leave no
/// record, so a login can be missed; none is named that no Agent ran on.
const RAN_LOGINS: &str = r#"
SELECT json_extract(selection_json, '$.executionProfile.reference_id') AS reference_id,
       json_extract(selection_json, '$.executionProfile.credential_generation')
           AS credential_generation
FROM agent_runtime_selections
WHERE provider_id = ?1
  AND json_extract(selection_json, '$.executionProfile.kind') = 'credential_reference'
UNION
SELECT json_extract(transition.record_json, '$.intent.source.executionProfile.reference_id'),
       json_extract(transition.record_json,
           '$.intent.source.executionProfile.credential_generation')
FROM agent_runtime_transitions AS transition
JOIN agents ON agents.agent_id = transition.agent_id
WHERE agents.provider_id = ?1
  AND json_extract(transition.record_json, '$.intent.source.executionProfile.kind')
      = 'credential_reference'
"#;

/// The logins a provider's Agents ran on, as `RAN_LOGINS` reads them.
pub(crate) struct RanLogins(Vec<RegisteredLogin>);

impl RanLogins {
    /// Whether an Agent ran on `profile`'s login, by any ID registered for it.
    pub(crate) fn contains(&self, profile: &ProviderCredentialProfileV1) -> bool {
        self.0.iter().any(|login| profile.is_login(login.profile()))
    }
}

pub(crate) async fn ran_logins_on(
    connection: &mut SqliteConnection,
    provider_id: &ProviderIdV1,
) -> Result<RanLogins, DomainStoreErrorV1> {
    let accounts = RegisteredAccounts::read_on(connection, provider_id).await?;
    let rows = sqlx::query(RAN_LOGINS)
        .bind(provider_id.as_str())
        .fetch_all(&mut *connection)
        .await
        .map_err(|error| map_sqlx("read_provider_recovery_agent_ran", error))?;
    Ok(RanLogins(
        rows.into_iter()
            .map(|row| {
                accounts.login(&AgentExecutionProfileV1::CredentialReference {
                    reference_id: row.get("reference_id"),
                    credential_generation: row.get("credential_generation"),
                })
            })
            .collect(),
    ))
}

/// Before a start the parent is on the preview. Afterwards only the Run
/// journal identifies it. A parent on another backend (parentClient) never
/// supplies a local Agent ID.
#[derive(Clone, Copy)]
pub enum Run<'a> {
    Launch(&'a AgentSpawnPreviewIntentV1),
    Agent(&'a AgentIdV1),
}

impl Run<'_> {
    /// The Agent that moves; a start has none yet.
    fn agent(&self) -> Option<&AgentIdV1> {
        match self {
            Self::Launch(_) => None,
            Self::Agent(agent) => Some(agent),
        }
    }

    /// A preference cannot make an unreadable parent block the child.
    async fn parent_login_on(
        self,
        connection: &mut SqliteConnection,
        provider: &ProviderIdV1,
    ) -> Option<RegisteredLogin> {
        let (child, agent, session) = match self {
            Self::Launch(request) => (None, request.parent_agent.clone(), request.parent.clone()),
            Self::Agent(child) => {
                let request = crate::agent_spawn::receipt_by_agent_id_on(connection, child)
                    .await
                    .ok()??
                    .plan
                    .request;
                (Some(child), request.parent_agent, request.parent)
            }
        };
        let parent = match agent {
            Some(parent) => parent.agent_id,
            None => {
                // Older Runs recorded only a Session. Follow its one other
                // owner across rehosts, just as the Run listing does.
                let owners = crate::session_agents::recorded_agents(&mut *connection, &[session?])
                    .await
                    .ok()?;
                crate::sole_lead(owners.iter().map(|(_, id)| id), child)?.clone()
            }
        };
        if Some(&parent) == child {
            return None;
        }
        if !crate::agent_runtime_close::is_open_on(connection, &parent)
            .await
            .ok()?
        {
            return None;
        }
        // An open Run keeps its login across provider process exits. During
        // a move, deferred wake or repair, leave the intended target free.
        let (login_provider, profile) =
            match crate::agent_runtime_transition::active_transition_on(connection, &parent)
                .await
                .ok()?
            {
                Some(change) => (
                    change.intent.target_provider_id().clone(),
                    change.intent.target_execution_profile,
                ),
                None => {
                    let selected =
                        crate::agent_runtime_transition::selection_on(connection, &parent)
                            .await
                            .ok()??;
                    (selected.provider_id, selected.execution_profile)
                }
            };
        if &login_provider != provider {
            return None;
        }
        RegisteredLogin::read_on(connection, provider, &profile)
            .await
            .ok()
    }

    pub(crate) async fn shares_on(
        self,
        connection: &mut SqliteConnection,
        account: &ProviderCredentialProfileV1,
    ) -> bool {
        self.parent_login_on(connection, &account.provider_id)
            .await
            .is_some_and(|parent| account.is_login(parent.profile()))
    }
}

/// Less room than this for each agent that shares it (in percent of the
/// limit) stops real work soon, however soon the rest would be lost.
const REAL_ROOM_PERCENT: f64 = 15.0;
/// Within this window before a sign-in ends, no new agent starts there by
/// itself while another login has room.
const LAST_HOUR_MS: i64 = 60 * 60 * 1000;

/// One account recovery may move an Agent to, with what ranks it.
struct UsableAccount<'a> {
    account: &'a ProviderRecoveryAccountV1,
    /// The share of its limit a recent reading shows used, else infinite.
    used: f64,
    /// When `used` was observed, when a room reading was attached.
    observed_at_ms: Option<i64>,
    /// Its week, with when that was read.
    week: Option<(ProviderAccountWeekV1, i64)>,
    /// When the provider says this sign-in ends (epoch ms), if known.
    login_expires_at_ms: Option<i64>,
}

impl UsableAccount<'_> {
    /// Lower comes first, field by field: a known reading, not in a sign-in's
    /// last hour (for new launches), real room, a login the lead isn't using,
    /// real room also once shared with the `arrivals` its reading doesn't show
    /// yet, one whose other model is used up, and then the most room lost per
    /// hour (by the earlier of the week's end and the sign-in's end). Where
    /// the shared room is too small, only its size counts. Without weeks or a
    /// sign-in end, only the use counts. Callers must pass `week: Some(..)`
    /// uniformly whenever any candidate carries a week or a future sign-in end
    /// so scores stay on one scale.
    fn rank(
        used: f64,
        week: Option<ProviderAccountWeekV1>,
        login_expires_at_ms: Option<i64>,
        avoid_last_hour: bool,
        shared: bool,
        arrivals: usize,
        now: i64,
    ) -> (bool, bool, [bool; 4], f64) {
        const HOUR_MS: f64 = 60.0 * 60.0 * 1000.0;
        let last_hour = avoid_last_hour
            && login_expires_at_ms.is_some_and(|at| at.saturating_sub(now) <= LAST_HOUR_MS);
        if used.is_infinite() {
            return (true, last_hour, [false, shared, false, true], 0.0);
        }
        let room = 100.0 - used;
        let Some(mut week) = week else {
            return (false, last_hour, [false, shared, false, true], -room);
        };
        if let Some(expires_at_ms) = login_expires_at_ms
            && expires_at_ms > now
        {
            week.ends_at_ms = week.ends_at_ms.min(expires_at_ms);
        }
        let share = room / (arrivals + 1) as f64;
        if share < REAL_ROOM_PERCENT {
            let little = room < REAL_ROOM_PERCENT;
            return (false, last_hour, [little, shared, true, true], -share);
        }
        let hours = (week.ends_at_ms.saturating_sub(now) as f64 / HOUR_MS).max(1.0);
        let keeps = !week.spares_other_model;
        (
            false,
            last_hour,
            [false, shared, false, keeps],
            -share / hours,
        )
    }
}

/// The accounts of a policy that recovery may move an Agent to, in policy
/// order. An account without a recent reading counts as fuller than any with
/// one.
#[derive(Default)]
pub(crate) struct UsableAccounts<'a>(Vec<UsableAccount<'a>>);

impl UsableAccounts<'_> {
    pub(crate) fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Keeps only accounts `policy`'s recovery groups allow `source` to move
    /// to. Accounts in no group are unrestricted.
    pub(crate) fn retain_group_allowed(
        mut self,
        policy: &ProviderRecoveryPolicyV1,
        registered: &[ProviderCredentialProfileV1],
        identities: &dure_app::ProviderRecoveryAccountIdentitiesV1,
        source: &AgentExecutionProfileV1,
    ) -> Self {
        if !policy.groups.is_empty() {
            self.0.retain(|entry| {
                policy.group_allows(
                    registered,
                    identities,
                    source,
                    &entry.account.execution_profile(),
                )
            });
        }
        self
    }

    /// Adds what a look at the pool found for the Agent's model, however old:
    /// a window's use only grows until its reset. It never makes an account's
    /// use known that the store doesn't know.
    pub(crate) fn with_rooms(mut self, rooms: &[ProviderAccountRoomV1]) -> Self {
        for entry in &mut self.0 {
            if entry.used.is_finite()
                && let Some(room) = room_of(rooms, entry.account)
            {
                entry.used = entry.used.max(room.usage.used_percent.unwrap_or(0.0));
                entry.observed_at_ms = Some(room.usage.observed_at_ms);
                entry.week = room.week.map(|week| (week, room.usage.observed_at_ms));
                entry.login_expires_at_ms = room.login_expires_at_ms;
            }
        }
        self
    }

    /// The account to take first by `UsableAccount::rank`, then by prior use
    /// and policy order. Only a tie needs the scan of every Agent's runtime
    /// history. Without a `run` the choice is for a group that moves
    /// together, so agents that arrive don't change it halfway.
    pub(crate) async fn best_on(
        mut self,
        connection: &mut SqliteConnection,
        run: Option<Run<'_>>,
        now: i64,
    ) -> Result<Option<ProviderRecoveryAccountV1>, DomainStoreErrorV1> {
        let first = match self.0.as_slice() {
            [] => return Ok(None),
            [only] => return Ok(Some(only.account.clone())),
            [first, ..] => first.account,
        };
        let provider = &first.profile.provider_id;
        let has_expiry = self
            .0
            .iter()
            .any(|entry| entry.login_expires_at_ms.is_some_and(|at| at > now));
        let oldest_reading = self
            .0
            .iter()
            .filter_map(|entry| {
                entry
                    .week
                    .map(|(_, at)| at)
                    .or_else(|| has_expiry.then_some(entry.observed_at_ms).flatten())
            })
            .min();
        // Beside accounts with a week or a future sign-in end, one whose week
        // isn't known has a whole one so every candidate compares on one scale.
        let whole_week = oldest_reading
            .or_else(|| has_expiry.then_some(now))
            .map(|read_at| {
                let ends_at_ms = now + ProviderAccountWeekV1::LENGTH_MS;
                let spares_other_model = false;
                let week = ProviderAccountWeekV1 {
                    ends_at_ms,
                    spares_other_model,
                };
                (week, read_at)
            });
        for entry in &mut self.0 {
            entry.week = entry.week.or(whole_week);
        }
        let arrivals = match (&run, oldest_reading) {
            // A record that can't be read must not keep an Agent at its limit.
            (Some(run), Some(since)) => Arrivals::read_on(connection, provider, since, run.agent())
                .await
                .unwrap_or_default(),
            _ => Arrivals::default(),
        };
        let parent = match run {
            Some(run) => run.parent_login_on(connection, provider).await,
            None => None,
        };
        let avoid_last_hour = matches!(run, Some(Run::Launch(_)));
        let ranked = self
            .0
            .iter()
            .map(|entry| {
                let shared = parent
                    .as_ref()
                    .is_some_and(|p| entry.account.profile.is_login(p.profile()));
                let arrived = entry.week.map_or(0, |(_, read_at)| {
                    arrivals.on(&entry.account.profile, read_at)
                });
                (
                    UsableAccount::rank(
                        entry.used,
                        entry.week.map(|(week, _)| week),
                        entry.login_expires_at_ms,
                        avoid_last_hour,
                        shared,
                        arrived,
                        now,
                    ),
                    entry.account,
                )
            })
            .collect::<Vec<_>>();
        let best_rank = ranked
            .iter()
            .map(|(rank, _)| *rank)
            .reduce(|a, b| if a < b { a } else { b });
        let tied = ranked
            .into_iter()
            .filter(|(rank, _)| Some(*rank) == best_rank)
            .map(|(_, account)| account)
            .collect::<Vec<_>>();
        let best = match tied.as_slice() {
            [] => None,
            [only] => Some(*only),
            [first, ..] => {
                // A policy names accounts of its own provider only.
                let ran = ran_logins_on(connection, provider).await?;
                tied.iter()
                    .find(|account| ran.contains(&account.profile))
                    .or(Some(first))
                    .copied()
            }
        };
        Ok(best.cloned())
    }
}

/// The room a look found for `account`.
fn room_of<'a>(
    rooms: &'a [ProviderAccountRoomV1],
    account: &ProviderRecoveryAccountV1,
) -> Option<&'a ProviderAccountRoomV1> {
    rooms
        .iter()
        .find(|room| room.usage.profile == account.profile)
}

/// Agents that took a login since a reading (?2) of it, whose work isn't in
/// the reading yet: as first selected, as moved from another login, as a start
/// planned, and as a recovery is about to move them. A change that keeps the
/// login, such as one of the model or a restart, is none.
const ARRIVED: &str = r#"
SELECT agent_id,
       json_extract(selection_json, '$.executionProfile.reference_id') AS reference_id,
       json_extract(selection_json, '$.executionProfile.credential_generation')
           AS credential_generation,
       updated_at_ms AS at_ms
FROM agent_runtime_selections
WHERE provider_id = ?1 AND revision = 1 AND updated_at_ms > ?2
UNION ALL
SELECT transition.agent_id,
       json_extract(transition.record_json, '$.intent.targetExecutionProfile.reference_id'),
       json_extract(transition.record_json,
           '$.intent.targetExecutionProfile.credential_generation'),
       transition.created_at_ms
FROM agent_runtime_transitions AS transition
JOIN agents ON agents.agent_id = transition.agent_id
WHERE agents.provider_id = ?1 AND transition.created_at_ms > ?2
  AND transition.state NOT IN ('source_retained', 'superseded')
  AND json_extract(transition.record_json, '$.intent.targetExecutionProfile')
      IS NOT json_extract(transition.record_json, '$.intent.source.executionProfile')
UNION ALL
SELECT json_extract(receipt_json, '$.plan.agentId'),
       json_extract(receipt_json, '$.plan.request.executionProfile.reference_id'),
       json_extract(receipt_json, '$.plan.request.executionProfile.credential_generation'),
       created_at_ms
FROM agent_spawn_receipts
WHERE created_at_ms > ?2 AND state != 'failed'
  AND json_extract(receipt_json, '$.plan.request.providerId') = ?1
UNION ALL
SELECT agent_id,
       json_extract(record_json, '$.target.profile.referenceId'),
       json_extract(record_json, '$.target.profile.credentialGeneration'),
       NULL
FROM agent_recoveries
WHERE json_extract(record_json, '$.target.profile.providerId') = ?1
"#;

/// Each Agent that `ARRIVED` finds, with its login and when it took it;
/// `None` while a recovery still moves it.
#[derive(Default)]
struct Arrivals(Vec<(String, RegisteredLogin, Option<i64>)>);

impl Arrivals {
    async fn read_on(
        connection: &mut SqliteConnection,
        provider_id: &ProviderIdV1,
        since: i64,
        except: Option<&AgentIdV1>,
    ) -> Result<Self, DomainStoreErrorV1> {
        let accounts = RegisteredAccounts::read_on(connection, provider_id).await?;
        let unfinished = crate::agent_recovery::UNFINISHED;
        let rows = sqlx::query(AssertSqlSafe(format!("{ARRIVED} AND {unfinished}")))
            .bind(provider_id.as_str())
            .bind(since)
            .fetch_all(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_provider_recovery_arrivals", error))?;
        Ok(Self(
            rows.into_iter()
                .filter_map(|row| {
                    let agent = row.get::<Option<String>, _>("agent_id")?;
                    let profile = row.get::<Option<String>, _>("reference_id").map_or(
                        AgentExecutionProfileV1::ProviderDefault,
                        |reference_id| AgentExecutionProfileV1::CredentialReference {
                            reference_id,
                            credential_generation: row.get("credential_generation"),
                        },
                    );
                    let login = accounts.login(&profile);
                    (except.map(AgentIdV1::as_str) != Some(agent.as_str()))
                        .then(|| (agent, login, row.get("at_ms")))
                })
                .collect(),
        ))
    }

    /// How many Agents came to `account`'s login after `read_at`.
    fn on(&self, account: &ProviderCredentialProfileV1, read_at: i64) -> usize {
        self.count(read_at, |profile| account.is_login(profile))
    }

    fn count(&self, read_at: i64, matches: impl Fn(&AgentExecutionProfileV1) -> bool) -> usize {
        self.0
            .iter()
            .filter(|(_, login, at)| at.is_none_or(|at| at > read_at) && matches(login.profile()))
            .map(|(agent, ..)| agent)
            .collect::<BTreeSet<_>>()
            .len()
    }
}

/// The accounts of a pool the store does not know to be unusable, in policy
/// order, each with the share of its limit a recent reading shows used: not
/// one an Agent found signed out since its last reading, and not one at its
/// limit. They are the same for every Agent the pool serves.
pub(crate) struct OpenAccounts(Vec<(ProviderRecoveryAccountV1, f64)>);

impl OpenAccounts {
    /// The accounts recovery may move an Agent on `source` to: never the
    /// source's own login, or one in `unusable`.
    pub(crate) fn usable_from(
        &self,
        source: &RegisteredLogin,
        unusable: &[ProviderCredentialProfileV1],
    ) -> UsableAccounts<'_> {
        UsableAccounts(
            self.0
                .iter()
                .filter(|(account, _)| {
                    !account.profile.is_login(source.profile())
                        && !unusable
                            .iter()
                            .any(|profile| same_login(profile, &account.profile))
                })
                .map(|(account, used)| UsableAccount {
                    account,
                    used: *used,
                    observed_at_ms: None,
                    week: None,
                    login_expires_at_ms: None,
                })
                .collect(),
        )
    }
}

/// The share of its limit the login's newest reading shows used, and when it
/// was made. An Agent's report of the limit is one of all of it.
fn newest_used_percent(row: &sqlx::sqlite::SqliteRow) -> Option<(i64, f64)> {
    let polled: Option<i64> = row.get("observed_at_ms");
    let reported: Option<i64> = row.get("reported_at_ms");
    let used: Option<f64> = row.get("used_percent");
    match (polled, reported) {
        (_, Some(at)) if used.is_none() || polled.is_none_or(|polled| at >= polled) => {
            Some((at, 100.0))
        }
        _ => polled.zip(used),
    }
}

/// Matches the usage UI's 30-minute observation window. Unknown and stale
/// accounts stay eligible after freshly observed candidates.
fn recent_used_percent(row: &sqlx::sqlite::SqliteRow, observed_at_ms: i64) -> Option<f64> {
    newest_used_percent(row)
        .filter(|(at, _)| ProviderRecoveryUsageV1::is_recent(*at, observed_at_ms))
        .map(|(_, used)| used)
}

/// The provider's logins whose newest stored usage or reported limit is
/// exhausted (`>= 100%`): with `observed_at_ms`, one recent then, matching
/// `open_accounts_on`; without, however old it is.
pub(crate) async fn exhausted_on(
    connection: &mut SqliteConnection,
    provider_id: &ProviderIdV1,
    observed_at_ms: Option<i64>,
) -> Result<Vec<ProviderCredentialProfileV1>, DomainStoreErrorV1> {
    let rows = sqlx::query(AssertSqlSafe(format!(
        "SELECT reference_id, credential_generation, used_percent, observed_at_ms, \
         reported_at_ms, {SIGNED_OUT} AS signed_out \
         FROM ({LOGINS}) WHERE provider_id = ?1 \
         GROUP BY credential_generation ORDER BY reference_id"
    )))
    .bind(provider_id.as_str())
    .fetch_all(&mut *connection)
    .await
    .map_err(|error| map_sqlx("read_provider_recovery_exhausted", error))?;
    let mut exhausted = Vec::new();
    for row in rows {
        if row.get::<bool, _>("signed_out") {
            continue;
        }
        let used = match observed_at_ms {
            Some(at) => recent_used_percent(&row, at),
            None => newest_used_percent(&row).map(|(_, used)| used),
        };
        if used.is_some_and(|used| used >= 100.0) {
            exhausted.push(ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: provider_id.clone(),
                reference_id: row.get("reference_id"),
                credential_generation: row.get("credential_generation"),
            });
        }
    }
    Ok(exhausted)
}

pub(crate) async fn open_accounts_on(
    connection: &mut SqliteConnection,
    accounts: &[ProviderRecoveryAccountV1],
    observed_at_ms: i64,
) -> Result<OpenAccounts, DomainStoreErrorV1> {
    let mut open = Vec::new();
    for account in accounts {
        if let Some(used) = open_usage_on(connection, account, observed_at_ms, None).await? {
            open.push((account.clone(), used));
        }
    }
    Ok(OpenAccounts(open))
}

/// The launch observer may have seen a newer sign-in on this login. It
/// supersedes only the report it saw. A subsequent sign-out or an active
/// usage limit still takes the login out of the pool.
async fn open_usage_on(
    connection: &mut SqliteConnection,
    account: &ProviderRecoveryAccountV1,
    observed_at_ms: i64,
    superseded_sign_out_at_ms: Option<i64>,
) -> Result<Option<f64>, DomainStoreErrorV1> {
    let row = sqlx::query(AssertSqlSafe(format!(
        "SELECT used_percent, observed_at_ms, reported_at_ms, signed_out_at_ms, {SIGNED_OUT} AS signed_out \
        FROM ({LOGINS}) WHERE provider_id = ?1 AND credential_generation = ?2 LIMIT 1"
    )))
    .bind(account.profile.provider_id.as_str())
    .bind(&account.profile.credential_generation)
    .fetch_optional(&mut *connection)
    .await
    .map_err(|error| map_sqlx("select_provider_recovery_account", error))?;
    if row.as_ref().is_some_and(|row| {
        row.get::<bool, _>("signed_out")
            && row.get::<Option<i64>, _>("signed_out_at_ms") != superseded_sign_out_at_ms
    }) {
        return Ok(None);
    }
    let usage = row.and_then(|row| recent_used_percent(&row, observed_at_ms));
    Ok(match usage {
        Some(used) if used >= 100.0 => None,
        _ => Some(usage.unwrap_or(f64::INFINITY)),
    })
}

impl crate::SqliteDomainStore {
    pub const PARENT_ACCOUNT_NOTICE: &str =
        "Dure used the lead’s account because no other eligible account was known to have room.";

    /// A notice describes the selected login, without choosing again.
    pub async fn shares_parent_account(
        &self,
        agent: &AgentIdV1,
        account: &ProviderCredentialProfileV1,
    ) -> bool {
        let Ok(mut connection) = self.pool.acquire().await else {
            return false;
        };
        Run::Agent(agent).shares_on(&mut connection, account).await
    }

    /// Rank every service with the same account order. The index keeps a
    /// reading paired with its model and effort, even for two on one login.
    /// Return the eligible rows from this same read for Auto effort.
    pub async fn best_provider_for_launch(
        &self,
        request: Option<&AgentSpawnPreviewIntentV1>,
        rooms: &[ProviderLaunchRoomV1],
        now: i64,
    ) -> Result<Option<dure_app::ProviderLaunchSelectionV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("select_launch_provider", error))?;
        let mut best = None;
        let mut unknown = None;
        let mut eligible = Vec::new();
        for provider in rooms
            .iter()
            .map(|room| &room.provider_id)
            .collect::<BTreeSet<_>>()
        {
            let readings = rooms
                .iter()
                .enumerate()
                .filter(|(_, room)| &room.provider_id == provider);
            let since = readings
                .clone()
                .filter_map(|(_, room)| room.reading.map(|(_, at)| at))
                .filter(|at| ProviderRecoveryUsageV1::is_recent(*at, now))
                .min();
            let arrivals = match since {
                Some(at) => Arrivals::read_on(&mut connection, provider, at, None)
                    .await
                    .unwrap_or_default(),
                None => Arrivals::default(),
            };
            let parent = match request {
                Some(request) => {
                    Run::Launch(request)
                        .parent_login_on(&mut connection, provider)
                        .await
                }
                None => None,
            };
            for (index, room) in readings {
                if let Some(account) = &room.account
                    && open_usage_on(
                        &mut connection,
                        account,
                        now,
                        room.superseded_sign_out_at_ms,
                    )
                    .await?
                    .is_none()
                {
                    continue;
                }
                let Some((used, at)) = room
                    .reading
                    .filter(|(_, at)| ProviderRecoveryUsageV1::is_recent(*at, now))
                else {
                    eligible.push(index);
                    unknown.get_or_insert(index);
                    continue;
                };
                if !(0.0..100.0).contains(&used) {
                    continue;
                }
                eligible.push(index);
                let matches = |profile: &AgentExecutionProfileV1| match &room.account {
                    Some(account) => account.profile.is_login(profile),
                    None => matches!(profile, AgentExecutionProfileV1::ProviderDefault),
                };
                let shared = parent.as_ref().is_some_and(|p| matches(p.profile()));
                let week = room.week.unwrap_or(ProviderAccountWeekV1 {
                    ends_at_ms: now + ProviderAccountWeekV1::LENGTH_MS,
                    spares_other_model: false,
                });
                let rank = UsableAccount::rank(
                    used,
                    Some(week),
                    room.login_expires_at_ms,
                    true,
                    shared,
                    arrivals.count(at, matches),
                    now,
                );
                if best.is_none_or(|(_, current)| rank < current) {
                    best = Some((index, rank));
                }
            }
        }
        Ok(best
            .map(|(index, _)| (index, true))
            .or_else(|| unknown.map(|index| (index, false)))
            .map(|(index, fresh)| dure_app::ProviderLaunchSelectionV1 {
                index,
                fresh,
                eligible,
            }))
    }

    /// The same exclusions and tie break as recovery, but a launch needs
    /// positive evidence of room for its model. Never publish that model's
    /// usage as the login's usage.
    pub async fn best_launch_account(
        &self,
        policy: &dure_app::ProviderRecoveryPolicyV1,
        source: &AgentExecutionProfileV1,
        excluded: &[ProviderCredentialProfileV1],
        rooms: &[ProviderAccountRoomV1],
        now: i64,
        run: Run<'_>,
    ) -> Result<Option<ProviderRecoveryAccountV1>, DomainStoreErrorV1> {
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("select_launch_account", error))?;
        let login = RegisteredLogin::read_on(&mut connection, &policy.provider_id, source).await?;
        let open = open_accounts_on(&mut connection, &policy.accounts, now).await?;
        let mut candidates = open.usable_from(&login, excluded);
        candidates.0.retain_mut(|entry| {
            let Some(room) = room_of(rooms, entry.account) else {
                return false;
            };
            entry.used = room.usage.used_percent.unwrap_or(f64::INFINITY);
            entry.observed_at_ms = Some(room.usage.observed_at_ms);
            entry.week = room.week.map(|week| (week, room.usage.observed_at_ms));
            entry.login_expires_at_ms = room.login_expires_at_ms;
            ProviderRecoveryUsageV1::is_recent(room.usage.observed_at_ms, now) && entry.used < 100.0
        });
        candidates.best_on(&mut connection, Some(run), now).await
    }
}

/// Exercise the selector without a Run in the pool tests.
#[cfg(test)]
pub(crate) async fn select_on(
    connection: &mut SqliteConnection,
    accounts: &[ProviderRecoveryAccountV1],
    source: &RegisteredLogin,
    unusable: &[ProviderCredentialProfileV1],
    observed_at_ms: i64,
) -> Result<Option<ProviderRecoveryAccountV1>, DomainStoreErrorV1> {
    open_accounts_on(connection, accounts, observed_at_ms)
        .await?
        .usable_from(source, unusable)
        .best_on(connection, None, observed_at_ms)
        .await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::SqliteDomainStore;
    use dure_app::{CURRENT_STORE_SCHEMA_VERSION, DomainStore, ProviderRecoveryStore};
    use tempfile::TempDir;

    /// A store from before sign-out reports keeps its readings and gains the
    /// column, so an Agent's sign-out can be recorded on the same row.
    #[tokio::test]
    async fn schema_fifty_five_gains_sign_out_reports_and_keeps_readings() {
        let root = TempDir::new().unwrap();
        let path = root.path().join("store.sqlite");
        let store = SqliteDomainStore::open(&path).await.unwrap();
        // On another pooled connection, the positional INSERT could prepare
        // against that connection's cached copy of the current table.
        let mut connection = store.pool.acquire().await.unwrap();
        for statement in [
            "DROP TABLE provider_recovery_usage",
            "CREATE TABLE provider_recovery_usage (provider_id TEXT NOT NULL, \
             reference_id TEXT NOT NULL, credential_generation TEXT NOT NULL, \
             used_percent REAL, observed_at_ms INTEGER, reported_at_ms INTEGER, \
             PRIMARY KEY (provider_id, reference_id, credential_generation))",
            "INSERT INTO provider_recovery_usage VALUES \
             ('claude', 'credential.account-a', 'generation-a', 40.0, 100, NULL)",
            "UPDATE store_metadata SET schema_version = 55",
        ] {
            sqlx::query(statement)
                .execute(&mut *connection)
                .await
                .unwrap();
        }
        drop(connection);
        store.close().await;

        let migrated = SqliteDomainStore::open(&path).await.unwrap();
        assert_eq!(
            migrated.schema_info().schema_version,
            CURRENT_STORE_SCHEMA_VERSION
        );
        let provider_id = ProviderIdV1::new("claude").unwrap();
        assert!(
            migrated
                .provider_recovery_signed_out(&provider_id)
                .await
                .unwrap()
                .is_empty()
        );
        let mut connection = migrated.pool.acquire().await.unwrap();
        report_on(
            &mut connection,
            &provider_id,
            &RegisteredAccounts::default().login(&AgentExecutionProfileV1::CredentialReference {
                reference_id: "credential.account-a".into(),
                credential_generation: Some("generation-a".into()),
            }),
            AccountRecoveryCauseV1::SignedOut,
            200,
        )
        .await
        .unwrap();
        let used: Option<f64> = sqlx::query_scalar(
            "SELECT used_percent FROM provider_recovery_usage WHERE reference_id = 'credential.account-a'",
        )
        .fetch_one(&mut *connection)
        .await
        .unwrap();
        assert_eq!(used, Some(40.0));
        drop(connection);
        let signed_out = migrated
            .provider_recovery_signed_out(&provider_id)
            .await
            .unwrap();
        assert_eq!(signed_out.len(), 1);
        assert_eq!(signed_out[0].profile.reference_id, "credential.account-a");
        assert_eq!(signed_out[0].signed_out_at_ms, 200);
    }

    #[tokio::test]
    async fn launch_can_supersede_only_the_observed_sign_out_and_never_a_limit() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("pool.sqlite"))
            .await
            .unwrap();
        let mut connection = store.pool.acquire().await.unwrap();
        let provider_id = ProviderIdV1::new("codex").unwrap();
        let account = ProviderRecoveryAccountV1 {
            profile: ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: provider_id.clone(),
                reference_id: "credential.a".into(),
                credential_generation: "generation-a".into(),
            },
            name: "Fixture".into(),
        };
        let login = RegisteredAccounts::default().login(&account.execution_profile());
        report_on(
            &mut connection,
            &provider_id,
            &login,
            AccountRecoveryCauseV1::SignedOut,
            100,
        )
        .await
        .unwrap();
        assert!(
            open_usage_on(&mut connection, &account, 300, None)
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            open_usage_on(&mut connection, &account, 300, Some(100))
                .await
                .unwrap()
                .is_some()
        );
        report_on(
            &mut connection,
            &provider_id,
            &login,
            AccountRecoveryCauseV1::SignedOut,
            200,
        )
        .await
        .unwrap();
        assert!(
            open_usage_on(&mut connection, &account, 300, Some(100))
                .await
                .unwrap()
                .is_none()
        );
        report_on(
            &mut connection,
            &provider_id,
            &login,
            AccountRecoveryCauseV1::Limit,
            250,
        )
        .await
        .unwrap();
        assert!(
            open_usage_on(&mut connection, &account, 300, Some(200))
                .await
                .unwrap()
                .is_none()
        );
        assert!(
            open_accounts_on(&mut connection, &[account], 300)
                .await
                .unwrap()
                .0
                .is_empty()
        );
    }

    /// One reading of a pool answers for every Agent on it: each is offered
    /// all but its own login, whichever ID names it, and nobody one that is
    /// signed out or at its limit.
    #[tokio::test]
    async fn agents_on_one_pool_are_each_offered_the_others_logins() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("pool.sqlite"))
            .await
            .unwrap();
        let mut connection = store.pool.acquire().await.unwrap();
        let provider_id = ProviderIdV1::new("claude").unwrap();
        let registered = |profile| RegisteredAccounts::default().login(&profile);
        let login = |name: &str| {
            registered(AgentExecutionProfileV1::CredentialReference {
                reference_id: format!("credential.{name}"),
                credential_generation: Some(format!("generation-{name}")),
            })
        };
        for (name, cause) in [
            ("out", AccountRecoveryCauseV1::SignedOut),
            ("full", AccountRecoveryCauseV1::Limit),
        ] {
            report_on(&mut connection, &provider_id, &login(name), cause, 200)
                .await
                .unwrap();
        }
        let pool = ["a", "out", "b", "full", "c"].map(|name| ProviderRecoveryAccountV1 {
            profile: ProviderCredentialProfileV1 {
                schema_version: dure_app::PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                provider_id: provider_id.clone(),
                reference_id: format!("credential.{name}"),
                credential_generation: format!("generation-{name}"),
            },
            name: name.into(),
        });

        let open = open_accounts_on(&mut connection, &pool, 300).await.unwrap();

        let offered = |source: &RegisteredLogin, unusable: &[_]| {
            let UsableAccounts(accounts) = open.usable_from(source, unusable);
            accounts
                .into_iter()
                .map(|entry| entry.account.name.clone())
                .collect::<Vec<_>>()
        };
        assert_eq!(offered(&login("a"), &[]), ["b", "c"]);
        assert_eq!(offered(&login("b"), &[]), ["a", "c"]);
        assert_eq!(offered(&login("elsewhere"), &[]), ["a", "b", "c"]);
        assert_eq!(
            offered(&registered(AgentExecutionProfileV1::ProviderDefault), &[]),
            ["a", "b", "c"]
        );
        let renamed = registered(AgentExecutionProfileV1::CredentialReference {
            reference_id: "credential.another-id".into(),
            credential_generation: Some("generation-c".into()),
        });
        assert_eq!(offered(&renamed, &[]), ["a", "b"]);
        assert_eq!(offered(&login("a"), &[pool[2].profile.clone()]), ["c"]);
    }

    /// An old reading of a full login isn't recent any more, but asked without
    /// a time it counts until a newer one shows room.
    #[tokio::test]
    async fn a_login_last_read_used_up_stays_so_until_a_newer_reading() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("used-up.sqlite"))
            .await
            .unwrap();
        let mut connection = store.pool.acquire().await.unwrap();
        let claude = ProviderIdV1::new("claude").unwrap();
        let profile = ProviderCredentialProfileV1 {
            schema_version: dure_app::PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
            provider_id: claude.clone(),
            reference_id: "credential.full".into(),
            credential_generation: "generation-full".into(),
        };
        let hour = 3_600_000;
        for (used_percent, read_at_ms, recent, last) in
            [(100.0, 0, false, true), (20.0, 2 * hour, false, false)]
        {
            observe_on(
                &mut connection,
                &ProviderRecoveryUsageV1 {
                    profile: profile.clone(),
                    used_percent: Some(used_percent),
                    observed_at_ms: read_at_ms,
                },
            )
            .await
            .unwrap();
            for (at, full) in [(Some(3 * hour), recent), (None, last)] {
                let found = exhausted_on(&mut connection, &claude, at).await.unwrap();
                assert_eq!(!found.is_empty(), full, "{used_percent} {at:?}");
            }
        }
    }

    /// agy limits each group of its models, so an Agent at one group's limit
    /// leaves its login open for the others (#1925). A sign-out is the login's.
    #[tokio::test]
    async fn a_quota_groups_limit_leaves_its_login_open() {
        let root = TempDir::new().unwrap();
        let store = SqliteDomainStore::open(root.path().join("groups.sqlite"))
            .await
            .unwrap();
        let mut connection = store.pool.acquire().await.unwrap();
        for (provider, open) in [("antigravity", vec!["full"]), ("claude", vec![])] {
            let provider_id = ProviderIdV1::new(provider).unwrap();
            let mut pool = Vec::new();
            for (name, cause) in [
                ("full", AccountRecoveryCauseV1::Limit),
                ("out", AccountRecoveryCauseV1::SignedOut),
            ] {
                let profile = ProviderCredentialProfileV1 {
                    schema_version: dure_app::PROVIDER_CREDENTIAL_PROFILE_SCHEMA_VERSION_V1,
                    provider_id: provider_id.clone(),
                    reference_id: format!("credential.{name}"),
                    credential_generation: format!("generation-{name}"),
                };
                let login = RegisteredAccounts::default().login(
                    &AgentExecutionProfileV1::CredentialReference {
                        reference_id: profile.reference_id.clone(),
                        credential_generation: Some(profile.credential_generation.clone()),
                    },
                );
                report_on(&mut connection, &provider_id, &login, cause, 200)
                    .await
                    .unwrap();
                pool.push(ProviderRecoveryAccountV1 {
                    profile,
                    name: name.into(),
                });
            }
            let OpenAccounts(accounts) =
                open_accounts_on(&mut connection, &pool, 300).await.unwrap();
            let names: Vec<_> = accounts
                .iter()
                .map(|(account, _)| account.name.as_str())
                .collect();
            assert_eq!(names, open, "{provider}");
        }
    }
}
