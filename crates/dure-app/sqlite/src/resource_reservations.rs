//! Durable SQLite storage for named shared-resource reservations, standing UTC
//! blackout windows, and owner-set holder precedence (#5694).

use dure_app::{
    ALL_RESOURCES_WILDCARD, ActiveReservationV1, AgentIdV1, CallerIdentityV1,
    DEFAULT_RESOURCE_PRECEDENCE_V1, DomainStoreErrorV1,
    MAX_ACTIVE_RESOURCE_RESERVATIONS_PER_RESOURCE_V1, MAX_ACTIVE_RESOURCE_RESERVATIONS_TOTAL_V1,
    MAX_RESOURCE_BLACKOUTS_LISTED_V1, MAX_RESOURCE_BLACKOUTS_PER_RESOURCE_V1,
    MAX_RESOURCE_PRECEDENCE_RULES_V1, MAX_RESOURCE_RESERVATIONS_LISTED_V1,
    RESOURCE_RESERVATION_SCHEMA_VERSION_V1, ResourceBlackoutPutRequestV1, ResourceBlackoutRecordV1,
    ResourcePrecedenceRuleV1, ResourcePrecedenceSetRequestV1, ResourceReservationListV1,
    ResourceReservationReceiptV1, ResourceReservationRecordV1, ResourceReservationRequestV1,
    effective_resource_precedence, evaluate_resource_reservation, mask_to_weekdays,
    normalize_weekdays, reservation_belongs_to_caller, validate_holder, validate_id,
    validate_resource_name, weekdays_to_mask,
};
use sqlx::{Row, SqliteConnection};

use crate::SqliteDomainStore;
use crate::error::{corrupt_identifier, corrupt_row, map_sqlx};
use crate::schema::{begin_immediate, finish_transaction};

pub(crate) const CREATE_ALL: [&str; 5] = [
    "CREATE TABLE IF NOT EXISTS resource_reservations (
    reservation_id TEXT PRIMARY KEY NOT NULL,
    resource TEXT NOT NULL,
    holder TEXT NOT NULL,
    agent_id TEXT,
    starts_at_ms INTEGER NOT NULL,
    ends_at_ms INTEGER NOT NULL,
    note TEXT,
    session_id TEXT,
    owner_created INTEGER NOT NULL DEFAULT 0,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
)",
    "CREATE INDEX IF NOT EXISTS idx_resource_reservations_resource_window
    ON resource_reservations (resource, ends_at_ms, starts_at_ms)",
    "CREATE TABLE IF NOT EXISTS resource_blackouts (
    blackout_id TEXT PRIMARY KEY NOT NULL,
    resource TEXT NOT NULL,
    days_mask INTEGER NOT NULL,
    start_minute_utc INTEGER NOT NULL,
    end_minute_utc INTEGER NOT NULL,
    override_min_precedence INTEGER,
    label TEXT,
    created_at_ms INTEGER NOT NULL,
    updated_at_ms INTEGER NOT NULL
)",
    "CREATE INDEX IF NOT EXISTS idx_resource_blackouts_resource
    ON resource_blackouts (resource)",
    "CREATE TABLE IF NOT EXISTS resource_precedence (
    resource TEXT NOT NULL,
    holder TEXT NOT NULL,
    precedence INTEGER NOT NULL,
    note TEXT,
    updated_at_ms INTEGER NOT NULL,
    PRIMARY KEY (resource, holder)
)",
];

/// Verified caller authority for reservation operations.
#[derive(Clone, Debug)]
pub enum ReservationCaller<'a> {
    /// Local non-agent caller verified via OS peer inspection.
    Owner,
    /// Local registered Dure Agent verified via OS peer inspection. Precedence
    /// and ownership use its immutable `AgentIdV1` only.
    VerifiedAgent(&'a AgentIdV1),
    /// Local standalone Hmux session verified via OS peer inspection.
    VerifiedSession(&'a str),
    /// Caller without OS-verified local identity (SSH gateway, persistent
    /// connection, or platform without peer identity).
    Unverified,
}

/// What `release_resource_reservations` targets.
#[derive(Clone, Debug)]
pub enum ResourceReleaseTarget<'a> {
    ById(&'a str),
    ByResource {
        resource: &'a str,
        holder: Option<&'a str>,
        all: bool,
    },
}

/// Outcome of a release request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ResourceReleaseOutcome {
    Released(Vec<ResourceReservationRecordV1>),
    Forbidden,
    HolderOrAllRequired,
}

fn decode_active_row(
    row: &sqlx::sqlite::SqliteRow,
    rules: &[ResourcePrecedenceRuleV1],
) -> Result<ActiveReservationV1, DomainStoreErrorV1> {
    let agent_id_raw: Option<String> = row.get("agent_id");
    let agent_id = agent_id_raw
        .map(AgentIdV1::new)
        .transpose()
        .map_err(|error| corrupt_identifier("resource_reservations.agent_id", error))?;
    let owner_created = row.get::<i64, _>("owner_created") != 0;
    let resource: String = row.get("resource");
    let holder: String = row.get("holder");
    let precedence = if let Some(id) = agent_id.as_ref() {
        effective_resource_precedence(&resource, id.as_str(), rules)
    } else if owner_created {
        effective_resource_precedence(&resource, &holder, rules)
    } else {
        DEFAULT_RESOURCE_PRECEDENCE_V1
    };
    Ok(ActiveReservationV1 {
        record: ResourceReservationRecordV1 {
            schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
            reservation_id: row.get("reservation_id"),
            resource,
            holder,
            agent_id,
            starts_at_ms: row.get("starts_at_ms"),
            ends_at_ms: row.get("ends_at_ms"),
            precedence,
            note: row.get("note"),
            created_at_ms: row.get("created_at_ms"),
            updated_at_ms: row.get("updated_at_ms"),
        },
        owner_created,
        verified_session_id: row.get("session_id"),
    })
}

fn decode_blackout_row(
    row: &sqlx::sqlite::SqliteRow,
) -> Result<ResourceBlackoutRecordV1, DomainStoreErrorV1> {
    let mask_raw: i64 = row.get("days_mask");
    let mask = u8::try_from(mask_raw).map_err(|error| {
        corrupt_row(
            "resource_blackouts.days_mask",
            sqlx::Error::Decode(Box::new(error)),
        )
    })?;
    let start_raw: i64 = row.get("start_minute_utc");
    let start_minute_utc = u16::try_from(start_raw).map_err(|error| {
        corrupt_row(
            "resource_blackouts.start_minute_utc",
            sqlx::Error::Decode(Box::new(error)),
        )
    })?;
    let end_raw: i64 = row.get("end_minute_utc");
    let end_minute_utc = u16::try_from(end_raw).map_err(|error| {
        corrupt_row(
            "resource_blackouts.end_minute_utc",
            sqlx::Error::Decode(Box::new(error)),
        )
    })?;
    let override_raw: Option<i64> = row.get("override_min_precedence");
    let override_min_precedence = override_raw
        .map(i32::try_from)
        .transpose()
        .map_err(|error| {
            corrupt_row(
                "resource_blackouts.override_min_precedence",
                sqlx::Error::Decode(Box::new(error)),
            )
        })?;
    Ok(ResourceBlackoutRecordV1 {
        schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
        blackout_id: row.get("blackout_id"),
        resource: row.get("resource"),
        days_of_week: mask_to_weekdays(mask),
        start_minute_utc,
        end_minute_utc,
        override_min_precedence,
        label: row.get("label"),
        created_at_ms: row.get("created_at_ms"),
        updated_at_ms: row.get("updated_at_ms"),
    })
}

fn decode_precedence_row(
    row: &sqlx::sqlite::SqliteRow,
) -> Result<ResourcePrecedenceRuleV1, DomainStoreErrorV1> {
    let rank_raw: i64 = row.get("precedence");
    let precedence = i32::try_from(rank_raw).map_err(|error| {
        corrupt_row(
            "resource_precedence.precedence",
            sqlx::Error::Decode(Box::new(error)),
        )
    })?;
    Ok(ResourcePrecedenceRuleV1 {
        schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
        resource: row.get("resource"),
        holder: row.get("holder"),
        precedence,
        note: row.get("note"),
        updated_at_ms: row.get("updated_at_ms"),
    })
}

async fn load_precedence_on(
    connection: &mut SqliteConnection,
    resource: Option<&str>,
) -> Result<Vec<ResourcePrecedenceRuleV1>, DomainStoreErrorV1> {
    let rows = match resource {
        Some(res) => {
            sqlx::query(
                "SELECT resource, holder, precedence, note, updated_at_ms
                 FROM resource_precedence
                 WHERE resource = ?1 OR resource = ?2
                 ORDER BY resource, holder",
            )
            .bind(res)
            .bind(ALL_RESOURCES_WILDCARD)
            .fetch_all(connection)
            .await
        }
        None => {
            sqlx::query(
                "SELECT resource, holder, precedence, note, updated_at_ms
                 FROM resource_precedence
                 ORDER BY resource, holder",
            )
            .fetch_all(connection)
            .await
        }
    }
    .map_err(|error| map_sqlx("read_resource_precedence", error))?;
    rows.iter().map(decode_precedence_row).collect()
}

async fn load_blackouts_on(
    connection: &mut SqliteConnection,
    resource: Option<&str>,
    limit: Option<usize>,
) -> Result<Vec<ResourceBlackoutRecordV1>, DomainStoreErrorV1> {
    let limit = limit.map(|value| i64::try_from(value).unwrap_or(i64::MAX));
    let rows = match (resource, limit) {
        (Some(res), Some(limit)) => {
            sqlx::query(
                "SELECT blackout_id, resource, days_mask, start_minute_utc, end_minute_utc,
                        override_min_precedence, label, created_at_ms, updated_at_ms
                 FROM resource_blackouts
                 WHERE resource = ?1 OR resource = ?2
                 ORDER BY resource, start_minute_utc, end_minute_utc, blackout_id
                 LIMIT ?3",
            )
            .bind(res)
            .bind(ALL_RESOURCES_WILDCARD)
            .bind(limit)
            .fetch_all(connection)
            .await
        }
        (Some(res), None) => {
            sqlx::query(
                "SELECT blackout_id, resource, days_mask, start_minute_utc, end_minute_utc,
                        override_min_precedence, label, created_at_ms, updated_at_ms
                 FROM resource_blackouts
                 WHERE resource = ?1 OR resource = ?2
                 ORDER BY resource, start_minute_utc, end_minute_utc, blackout_id",
            )
            .bind(res)
            .bind(ALL_RESOURCES_WILDCARD)
            .fetch_all(connection)
            .await
        }
        (None, Some(limit)) => {
            sqlx::query(
                "SELECT blackout_id, resource, days_mask, start_minute_utc, end_minute_utc,
                        override_min_precedence, label, created_at_ms, updated_at_ms
                 FROM resource_blackouts
                 ORDER BY resource, start_minute_utc, end_minute_utc, blackout_id
                 LIMIT ?1",
            )
            .bind(limit)
            .fetch_all(connection)
            .await
        }
        (None, None) => {
            sqlx::query(
                "SELECT blackout_id, resource, days_mask, start_minute_utc, end_minute_utc,
                        override_min_precedence, label, created_at_ms, updated_at_ms
                 FROM resource_blackouts
                 ORDER BY resource, start_minute_utc, end_minute_utc, blackout_id",
            )
            .fetch_all(connection)
            .await
        }
    }
    .map_err(|error| map_sqlx("read_resource_blackouts", error))?;
    rows.iter().map(decode_blackout_row).collect()
}

async fn load_active_reservations_on(
    connection: &mut SqliteConnection,
    resource: Option<&str>,
    now_ms: i64,
    rules: &[ResourcePrecedenceRuleV1],
    limit: Option<usize>,
) -> Result<Vec<ActiveReservationV1>, DomainStoreErrorV1> {
    if resource == Some(ALL_RESOURCES_WILDCARD) {
        return Ok(Vec::new());
    }
    let limit = limit.map(|value| i64::try_from(value).unwrap_or(i64::MAX));
    let rows = match (resource, limit) {
        (Some(res), Some(limit)) => {
            sqlx::query(
                "SELECT reservation_id, resource, holder, agent_id, starts_at_ms, ends_at_ms,
                        note, session_id, owner_created, created_at_ms, updated_at_ms
                 FROM resource_reservations
                 WHERE resource = ?1 AND ends_at_ms > ?2
                 ORDER BY starts_at_ms, ends_at_ms, reservation_id
                 LIMIT ?3",
            )
            .bind(res)
            .bind(now_ms)
            .bind(limit)
            .fetch_all(connection)
            .await
        }
        (Some(res), None) => {
            sqlx::query(
                "SELECT reservation_id, resource, holder, agent_id, starts_at_ms, ends_at_ms,
                        note, session_id, owner_created, created_at_ms, updated_at_ms
                 FROM resource_reservations
                 WHERE resource = ?1 AND ends_at_ms > ?2
                 ORDER BY starts_at_ms, ends_at_ms, reservation_id",
            )
            .bind(res)
            .bind(now_ms)
            .fetch_all(connection)
            .await
        }
        (None, Some(limit)) => {
            sqlx::query(
                "SELECT reservation_id, resource, holder, agent_id, starts_at_ms, ends_at_ms,
                        note, session_id, owner_created, created_at_ms, updated_at_ms
                 FROM resource_reservations
                 WHERE ends_at_ms > ?1
                 ORDER BY resource, starts_at_ms, ends_at_ms, reservation_id
                 LIMIT ?2",
            )
            .bind(now_ms)
            .bind(limit)
            .fetch_all(connection)
            .await
        }
        (None, None) => {
            sqlx::query(
                "SELECT reservation_id, resource, holder, agent_id, starts_at_ms, ends_at_ms,
                        note, session_id, owner_created, created_at_ms, updated_at_ms
                 FROM resource_reservations
                 WHERE ends_at_ms > ?1
                 ORDER BY resource, starts_at_ms, ends_at_ms, reservation_id",
            )
            .bind(now_ms)
            .fetch_all(connection)
            .await
        }
    }
    .map_err(|error| map_sqlx("read_resource_reservations", error))?;
    rows.iter()
        .map(|row| decode_active_row(row, rules))
        .collect()
}

async fn purge_expired_on(
    connection: &mut SqliteConnection,
    now_ms: i64,
) -> Result<(), DomainStoreErrorV1> {
    sqlx::query("DELETE FROM resource_reservations WHERE ends_at_ms <= ?1")
        .bind(now_ms)
        .execute(connection)
        .await
        .map_err(|error| map_sqlx("purge_expired_resource_reservations", error))?;
    Ok(())
}

fn caller_identity<'a>(
    caller: &'a ReservationCaller<'a>,
    resource: &str,
    holder: &'a str,
    rules: &[ResourcePrecedenceRuleV1],
) -> CallerIdentityV1<'a> {
    match caller {
        ReservationCaller::Owner => CallerIdentityV1::Owner {
            holder,
            precedence: effective_resource_precedence(resource, holder, rules),
        },
        ReservationCaller::VerifiedAgent(agent_id) => CallerIdentityV1::VerifiedAgent {
            agent_id,
            precedence: effective_resource_precedence(resource, agent_id.as_str(), rules),
        },
        ReservationCaller::VerifiedSession(session_id) => {
            CallerIdentityV1::VerifiedSession { session_id }
        }
        ReservationCaller::Unverified => CallerIdentityV1::Unverified,
    }
}

async fn evaluate_and_optionally_write_on(
    connection: &mut SqliteConnection,
    request: &ResourceReservationRequestV1,
    caller: &ReservationCaller<'_>,
    new_reservation_id: &str,
    window: dure_app::TimeWindowV1,
    now_ms: i64,
) -> Result<ResourceReservationReceiptV1, DomainStoreErrorV1> {
    if !request.dry_run {
        purge_expired_on(connection, now_ms).await?;
    }
    let rules = load_precedence_on(connection, Some(&request.resource)).await?;
    let existing =
        load_active_reservations_on(connection, Some(&request.resource), now_ms, &rules, None)
            .await?;
    let blackouts = load_blackouts_on(connection, Some(&request.resource), None).await?;

    let identity = caller_identity(caller, &request.resource, &request.holder, &rules);
    let caller_precedence = identity.precedence();
    let decision = evaluate_resource_reservation(
        &request.resource,
        window,
        &identity,
        request.preempt,
        &existing,
        &blackouts,
        now_ms,
    );

    if !decision.allowed {
        return Ok(ResourceReservationReceiptV1 {
            schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
            allowed: false,
            recorded: false,
            resource: request.resource.clone(),
            holder: request.holder.clone(),
            precedence: caller_precedence,
            window: decision.window,
            reservation: None,
            conflicts: decision.conflicts,
            blackouts: decision.blackouts,
            preempted: Vec::new(),
            replaced: Vec::new(),
            next_available_at_ms: decision.next_available_at_ms,
        });
    }

    let created_at_ms = decision
        .replaced
        .iter()
        .map(|record| record.created_at_ms)
        .min()
        .unwrap_or(now_ms);

    let (owner_created, agent_id, verified_session_id) = match caller {
        ReservationCaller::Owner => (true, None, None),
        ReservationCaller::VerifiedAgent(id) => (false, Some((*id).clone()), None),
        ReservationCaller::VerifiedSession(sid) => (false, None, Some((*sid).to_owned())),
        ReservationCaller::Unverified => (false, None, None),
    };

    let reservation_record = ResourceReservationRecordV1 {
        schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
        reservation_id: new_reservation_id.to_owned(),
        resource: request.resource.clone(),
        holder: request.holder.clone(),
        agent_id,
        starts_at_ms: decision.window.starts_at_ms,
        ends_at_ms: decision.window.ends_at_ms,
        precedence: caller_precedence,
        note: request.note.clone(),
        created_at_ms,
        updated_at_ms: now_ms,
    };

    if !request.dry_run {
        let removed_count = decision.replaced.len() + decision.preempted.len();
        if existing.len().saturating_sub(removed_count)
            >= MAX_ACTIVE_RESOURCE_RESERVATIONS_PER_RESOURCE_V1
        {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "resource",
                reason: "active reservation limit reached".into(),
            });
        }
        let total_active: i64 =
            sqlx::query_scalar("SELECT COUNT(*) FROM resource_reservations WHERE ends_at_ms > ?1")
                .bind(now_ms)
                .fetch_one(&mut *connection)
                .await
                .map_err(|error| map_sqlx("count_active_resource_reservations", error))?;
        if usize::try_from(total_active)
            .unwrap_or(usize::MAX)
            .saturating_sub(removed_count)
            >= MAX_ACTIVE_RESOURCE_RESERVATIONS_TOTAL_V1
        {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "resource",
                reason: "total active reservation limit reached".into(),
            });
        }
        for id in decision
            .replaced
            .iter()
            .chain(decision.preempted.iter())
            .map(|record| &record.reservation_id)
        {
            sqlx::query("DELETE FROM resource_reservations WHERE reservation_id = ?1")
                .bind(id)
                .execute(&mut *connection)
                .await
                .map_err(|error| map_sqlx("delete_replaced_reservation", error))?;
        }
        sqlx::query(
            "INSERT INTO resource_reservations (
                reservation_id, resource, holder, agent_id, starts_at_ms, ends_at_ms,
                note, session_id, owner_created, created_at_ms, updated_at_ms
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
        )
        .bind(&reservation_record.reservation_id)
        .bind(&reservation_record.resource)
        .bind(&reservation_record.holder)
        .bind(reservation_record.agent_id.as_ref().map(AgentIdV1::as_str))
        .bind(reservation_record.starts_at_ms)
        .bind(reservation_record.ends_at_ms)
        .bind(&reservation_record.note)
        .bind(&verified_session_id)
        .bind(i64::from(owner_created))
        .bind(reservation_record.created_at_ms)
        .bind(reservation_record.updated_at_ms)
        .execute(&mut *connection)
        .await
        .map_err(|error| map_sqlx("insert_resource_reservation", error))?;
    }

    Ok(ResourceReservationReceiptV1 {
        schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
        allowed: true,
        recorded: !request.dry_run,
        resource: request.resource.clone(),
        holder: request.holder.clone(),
        precedence: caller_precedence,
        window: decision.window,
        reservation: (!request.dry_run).then_some(reservation_record),
        conflicts: Vec::new(),
        blackouts: Vec::new(),
        preempted: decision.preempted,
        replaced: decision.replaced,
        next_available_at_ms: None,
    })
}

impl SqliteDomainStore {
    /// Evaluates a reservation check (read-only) or atomically acquires a
    /// reservation (under `BEGIN IMMEDIATE`) against active reservations,
    /// standing blackouts, and owner-set precedence.
    pub async fn reserve_resource(
        &self,
        request: &ResourceReservationRequestV1,
        caller: &ReservationCaller<'_>,
        new_reservation_id: &str,
        now_ms: i64,
    ) -> Result<ResourceReservationReceiptV1, DomainStoreErrorV1> {
        let window = request.validate(now_ms)?;
        validate_id("reservationId", new_reservation_id)?;
        if !request.dry_run && matches!(caller, ReservationCaller::Unverified) {
            return Err(DomainStoreErrorV1::InvalidRecord {
                field: "caller",
                reason: "must be verified to record a reservation".into(),
            });
        }

        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("reserve_resource", error))?;
        if request.dry_run {
            return evaluate_and_optionally_write_on(
                &mut connection,
                request,
                caller,
                new_reservation_id,
                window,
                now_ms,
            )
            .await;
        }
        begin_immediate(&mut connection, "reserve_resource").await?;
        let result = evaluate_and_optionally_write_on(
            &mut connection,
            request,
            caller,
            new_reservation_id,
            window,
            now_ms,
        )
        .await;
        finish_transaction(&mut connection, "reserve_resource", result).await
    }

    /// Releases matching active reservations, enforcing that non-owner callers
    /// may only release reservations proven to belong to them, and that owner
    /// resource-wide releases specify `--holder` or `--all`.
    pub async fn release_resource_reservations(
        &self,
        target: ResourceReleaseTarget<'_>,
        caller: &ReservationCaller<'_>,
        now_ms: i64,
    ) -> Result<ResourceReleaseOutcome, DomainStoreErrorV1> {
        match target {
            ResourceReleaseTarget::ById(id) => validate_id("reservationId", id)?,
            ResourceReleaseTarget::ByResource {
                resource, holder, ..
            } => {
                validate_resource_name(resource, false)?;
                if let Some(holder) = holder {
                    validate_holder(holder)?;
                }
            }
        }

        if matches!(caller, ReservationCaller::Unverified) {
            return Ok(ResourceReleaseOutcome::Forbidden);
        }
        if matches!(target, ResourceReleaseTarget::ByResource { all: true, .. })
            && !matches!(caller, ReservationCaller::Owner)
        {
            return Ok(ResourceReleaseOutcome::Forbidden);
        }
        if let (
            ReservationCaller::Owner,
            ResourceReleaseTarget::ByResource {
                holder: None,
                all: false,
                ..
            },
        ) = (caller, &target)
        {
            return Ok(ResourceReleaseOutcome::HolderOrAllRequired);
        }

        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("release_resource_reservations", error))?;
        begin_immediate(&mut connection, "release_resource_reservations").await?;

        let result = async {
            purge_expired_on(&mut connection, now_ms).await?;

            match target {
                ResourceReleaseTarget::ById(id) => {
                    let row = sqlx::query(
                        "SELECT reservation_id, resource, holder, agent_id, starts_at_ms, ends_at_ms,
                                note, session_id, owner_created, created_at_ms, updated_at_ms
                         FROM resource_reservations
                         WHERE reservation_id = ?1 AND ends_at_ms > ?2",
                    )
                    .bind(id)
                    .bind(now_ms)
                    .fetch_optional(&mut *connection)
                    .await
                    .map_err(|error| map_sqlx("read_reservation_for_release", error))?;
                    let Some(row) = row else {
                        return Ok(ResourceReleaseOutcome::Released(Vec::new()));
                    };
                    let resource: String = row.get("resource");
                    let rules = load_precedence_on(&mut connection, Some(&resource)).await?;
                    let active = decode_active_row(&row, &rules)?;
                    let allowed = match caller {
                        ReservationCaller::Owner => true,
                        _ => {
                            let identity = caller_identity(caller, &resource, "", &rules);
                            reservation_belongs_to_caller(&active, &identity)
                        }
                    };
                    if !allowed {
                        return Ok(ResourceReleaseOutcome::Forbidden);
                    }
                    sqlx::query("DELETE FROM resource_reservations WHERE reservation_id = ?1")
                        .bind(&active.record.reservation_id)
                        .execute(&mut *connection)
                        .await
                        .map_err(|error| map_sqlx("delete_resource_reservation", error))?;
                    Ok(ResourceReleaseOutcome::Released(vec![active.record]))
                }
                ResourceReleaseTarget::ByResource {
                    resource,
                    holder,
                    all,
                } => {
                    let rules = load_precedence_on(&mut connection, Some(resource)).await?;
                    let existing = load_active_reservations_on(
                        &mut connection,
                        Some(resource),
                        now_ms,
                        &rules,
                        None,
                    )
                    .await?;

                    let mut matching = Vec::new();
                    let mut saw_unowned_match = false;
                    for active in existing {
                        match caller {
                            ReservationCaller::Owner => {
                                if all {
                                    matching.push(active.record);
                                } else if let Some(wanted) = holder
                                    && (active.record.holder == wanted
                                        || active.record.agent_id.as_ref().map(AgentIdV1::as_str)
                                            == Some(wanted))
                                {
                                    matching.push(active.record);
                                }
                            }
                            _ => {
                                let identity = caller_identity(caller, resource, "", &rules);
                                let mine = reservation_belongs_to_caller(&active, &identity);
                                let name_matches = holder.is_none_or(|wanted| {
                                    active.record.holder == wanted
                                        || active.record.agent_id.as_ref().map(AgentIdV1::as_str)
                                            == Some(wanted)
                                });
                                if mine && name_matches {
                                    matching.push(active.record);
                                } else if holder.is_some_and(|wanted| {
                                    active.record.holder == wanted
                                        || active.record.agent_id.as_ref().map(AgentIdV1::as_str)
                                            == Some(wanted)
                                }) {
                                    saw_unowned_match = true;
                                }
                            }
                        }
                    }

                    if matching.is_empty() && saw_unowned_match {
                        return Ok(ResourceReleaseOutcome::Forbidden);
                    }

                    for record in &matching {
                        sqlx::query("DELETE FROM resource_reservations WHERE reservation_id = ?1")
                            .bind(&record.reservation_id)
                            .execute(&mut *connection)
                            .await
                            .map_err(|error| map_sqlx("delete_resource_reservation", error))?;
                    }
                    Ok(ResourceReleaseOutcome::Released(matching))
                }
            }
        }
        .await;

        finish_transaction(&mut connection, "release_resource_reservations", result).await
    }

    /// Lists active/upcoming reservations, standing blackouts, and precedence
    /// rules, filtered to one resource (including `"*"` for global rules) or all.
    pub async fn list_resource_reservations(
        &self,
        resource: Option<&str>,
        now_ms: i64,
    ) -> Result<ResourceReservationListV1, DomainStoreErrorV1> {
        if let Some(res) = resource {
            validate_resource_name(res, true)?;
        }
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("list_resource_reservations", error))?;

        let all_rules = load_precedence_on(&mut connection, resource).await?;
        let mut reservations: Vec<ResourceReservationRecordV1> = load_active_reservations_on(
            &mut connection,
            resource,
            now_ms,
            &all_rules,
            Some(MAX_RESOURCE_RESERVATIONS_LISTED_V1 + 1),
        )
        .await?
        .into_iter()
        .map(|active| active.record)
        .collect();
        let reservations_complete = reservations.len() <= MAX_RESOURCE_RESERVATIONS_LISTED_V1;
        reservations.truncate(MAX_RESOURCE_RESERVATIONS_LISTED_V1);

        let mut blackouts = load_blackouts_on(
            &mut connection,
            resource,
            Some(MAX_RESOURCE_BLACKOUTS_LISTED_V1 + 1),
        )
        .await?;
        let blackouts_complete = blackouts.len() <= MAX_RESOURCE_BLACKOUTS_LISTED_V1;
        blackouts.truncate(MAX_RESOURCE_BLACKOUTS_LISTED_V1);

        let mut precedence_rules = all_rules;
        let precedence_complete = precedence_rules.len() <= MAX_RESOURCE_PRECEDENCE_RULES_V1;
        precedence_rules.truncate(MAX_RESOURCE_PRECEDENCE_RULES_V1);

        Ok(ResourceReservationListV1 {
            schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
            now_ms,
            reservations,
            reservations_complete,
            blackouts,
            blackouts_complete,
            precedence_rules,
            precedence_complete,
        })
    }

    /// Adds or updates a standing recurring UTC blackout window.
    pub async fn put_resource_blackout(
        &self,
        request: &ResourceBlackoutPutRequestV1,
        generated_id: &str,
        now_ms: i64,
    ) -> Result<ResourceBlackoutRecordV1, DomainStoreErrorV1> {
        request.validate()?;
        let blackout_id = request.blackout_id.as_deref().unwrap_or(generated_id);
        validate_id("blackoutId", blackout_id)?;
        let normalized_days = normalize_weekdays(&request.days_of_week);
        let mask = weekdays_to_mask(&normalized_days);

        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("put_resource_blackout", error))?;
        begin_immediate(&mut connection, "put_resource_blackout").await?;

        let result = async {
            let existing: Option<(i64, String)> = sqlx::query_as(
                "SELECT created_at_ms, resource FROM resource_blackouts WHERE blackout_id = ?1",
            )
            .bind(blackout_id)
            .fetch_optional(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_blackout_for_upsert", error))?;

            let moves_into_resource = existing
                .as_ref()
                .is_none_or(|(_, existing_resource)| existing_resource != &request.resource);
            if moves_into_resource {
                let count: i64 = sqlx::query_scalar(
                    "SELECT count(*) FROM resource_blackouts WHERE resource = ?1",
                )
                .bind(&request.resource)
                .fetch_one(&mut *connection)
                .await
                .map_err(|error| map_sqlx("count_resource_blackouts", error))?;
                if usize::try_from(count).unwrap_or(usize::MAX)
                    >= MAX_RESOURCE_BLACKOUTS_PER_RESOURCE_V1
                {
                    return Err(DomainStoreErrorV1::InvalidRecord {
                        field: "resource",
                        reason: format!(
                            "may have at most {MAX_RESOURCE_BLACKOUTS_PER_RESOURCE_V1} blackout windows"
                        ),
                    });
                }
            }

            let created_at_ms = existing.map_or(now_ms, |(created, _)| created);
            sqlx::query(
                "INSERT INTO resource_blackouts (
                    blackout_id, resource, days_mask, start_minute_utc, end_minute_utc,
                    override_min_precedence, label, created_at_ms, updated_at_ms
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 ON CONFLICT(blackout_id) DO UPDATE SET
                    resource = excluded.resource,
                    days_mask = excluded.days_mask,
                    start_minute_utc = excluded.start_minute_utc,
                    end_minute_utc = excluded.end_minute_utc,
                    override_min_precedence = excluded.override_min_precedence,
                    label = excluded.label,
                    updated_at_ms = excluded.updated_at_ms",
            )
            .bind(blackout_id)
            .bind(&request.resource)
            .bind(i64::from(mask))
            .bind(i64::from(request.start_minute_utc))
            .bind(i64::from(request.end_minute_utc))
            .bind(request.override_min_precedence.map(i64::from))
            .bind(&request.label)
            .bind(created_at_ms)
            .bind(now_ms)
            .execute(&mut *connection)
            .await
            .map_err(|error| map_sqlx("write_resource_blackout", error))?;

            Ok(ResourceBlackoutRecordV1 {
                schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                blackout_id: blackout_id.to_owned(),
                resource: request.resource.clone(),
                days_of_week: normalized_days,
                start_minute_utc: request.start_minute_utc,
                end_minute_utc: request.end_minute_utc,
                override_min_precedence: request.override_min_precedence,
                label: request.label.clone(),
                created_at_ms,
                updated_at_ms: now_ms,
            })
        }
        .await;

        finish_transaction(&mut connection, "put_resource_blackout", result).await
    }

    /// Removes a standing blackout window by ID, returning the removed record.
    pub async fn remove_resource_blackout(
        &self,
        blackout_id: &str,
    ) -> Result<Option<ResourceBlackoutRecordV1>, DomainStoreErrorV1> {
        validate_id("blackoutId", blackout_id)?;
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("remove_resource_blackout", error))?;
        begin_immediate(&mut connection, "remove_resource_blackout").await?;

        let result = async {
            let row = sqlx::query(
                "SELECT blackout_id, resource, days_mask, start_minute_utc, end_minute_utc,
                        override_min_precedence, label, created_at_ms, updated_at_ms
                 FROM resource_blackouts WHERE blackout_id = ?1",
            )
            .bind(blackout_id)
            .fetch_optional(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_blackout_for_remove", error))?;
            let Some(row) = row else {
                return Ok(None);
            };
            let record = decode_blackout_row(&row)?;
            sqlx::query("DELETE FROM resource_blackouts WHERE blackout_id = ?1")
                .bind(blackout_id)
                .execute(&mut *connection)
                .await
                .map_err(|error| map_sqlx("delete_resource_blackout", error))?;
            Ok(Some(record))
        }
        .await;

        finish_transaction(&mut connection, "remove_resource_blackout", result).await
    }

    /// Sets an owner-configured precedence rank for `(resource, holder)`.
    pub async fn set_resource_precedence(
        &self,
        request: &ResourcePrecedenceSetRequestV1,
        now_ms: i64,
    ) -> Result<ResourcePrecedenceRuleV1, DomainStoreErrorV1> {
        request.validate()?;
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("set_resource_precedence", error))?;
        begin_immediate(&mut connection, "set_resource_precedence").await?;

        let result = async {
            let exists: Option<i64> = sqlx::query_scalar(
                "SELECT 1 FROM resource_precedence WHERE resource = ?1 AND holder = ?2",
            )
            .bind(&request.resource)
            .bind(&request.holder)
            .fetch_optional(&mut *connection)
            .await
            .map_err(|error| map_sqlx("check_resource_precedence_exists", error))?;

            if exists.is_none() {
                let count: i64 = sqlx::query_scalar("SELECT count(*) FROM resource_precedence")
                    .fetch_one(&mut *connection)
                    .await
                    .map_err(|error| map_sqlx("count_resource_precedence", error))?;
                if usize::try_from(count).unwrap_or(usize::MAX) >= MAX_RESOURCE_PRECEDENCE_RULES_V1
                {
                    return Err(DomainStoreErrorV1::InvalidRecord {
                        field: "holder",
                        reason: format!(
                            "at most {MAX_RESOURCE_PRECEDENCE_RULES_V1} precedence rules may be stored"
                        ),
                    });
                }
            }

            sqlx::query(
                "INSERT INTO resource_precedence (resource, holder, precedence, note, updated_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(resource, holder) DO UPDATE SET
                    precedence = excluded.precedence,
                    note = excluded.note,
                    updated_at_ms = excluded.updated_at_ms",
            )
            .bind(&request.resource)
            .bind(&request.holder)
            .bind(i64::from(request.precedence))
            .bind(&request.note)
            .bind(now_ms)
            .execute(&mut *connection)
            .await
            .map_err(|error| map_sqlx("write_resource_precedence", error))?;

            Ok(ResourcePrecedenceRuleV1 {
                schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                resource: request.resource.clone(),
                holder: request.holder.clone(),
                precedence: request.precedence,
                note: request.note.clone(),
                updated_at_ms: now_ms,
            })
        }
        .await;

        finish_transaction(&mut connection, "set_resource_precedence", result).await
    }

    /// Removes an owner-configured precedence rule, returning the removed rule.
    pub async fn remove_resource_precedence(
        &self,
        resource: &str,
        holder: &str,
    ) -> Result<Option<ResourcePrecedenceRuleV1>, DomainStoreErrorV1> {
        validate_resource_name(resource, true)?;
        validate_holder(holder)?;
        let mut connection = self
            .pool
            .acquire()
            .await
            .map_err(|error| map_sqlx("remove_resource_precedence", error))?;
        begin_immediate(&mut connection, "remove_resource_precedence").await?;

        let result = async {
            let row = sqlx::query(
                "SELECT resource, holder, precedence, note, updated_at_ms
                 FROM resource_precedence WHERE resource = ?1 AND holder = ?2",
            )
            .bind(resource)
            .bind(holder)
            .fetch_optional(&mut *connection)
            .await
            .map_err(|error| map_sqlx("read_precedence_for_remove", error))?;
            let Some(row) = row else {
                return Ok(None);
            };
            let rule = decode_precedence_row(&row)?;
            sqlx::query("DELETE FROM resource_precedence WHERE resource = ?1 AND holder = ?2")
                .bind(resource)
                .bind(holder)
                .execute(&mut *connection)
                .await
                .map_err(|error| map_sqlx("delete_resource_precedence", error))?;
            Ok(Some(rule))
        }
        .await;

        finish_transaction(&mut connection, "remove_resource_precedence", result).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::WeekdayV1;

    const MIN: i64 = 60_000;
    const HOUR: i64 = 60 * MIN;
    const DAY: i64 = 24 * HOUR;
    const SAT_2027_01_02: i64 = 20_820 * DAY;

    async fn open_temp_store() -> (tempfile::TempDir, SqliteDomainStore) {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteDomainStore::open(dir.path().join("store.sqlite"))
            .await
            .unwrap();
        (dir, store)
    }

    fn reserve_req(
        resource: &str,
        holder: &str,
        duration_ms: i64,
        dry_run: bool,
    ) -> ResourceReservationRequestV1 {
        ResourceReservationRequestV1 {
            schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
            resource: resource.into(),
            holder: holder.into(),
            starts_at_ms: None,
            ends_at_ms: None,
            duration_ms: Some(duration_ms),
            dry_run,
            preempt: true,
            note: Some("integration test".into()),
        }
    }

    #[tokio::test]
    async fn reserves_checks_preempts_respects_blackouts_and_releases() {
        let (_dir, store) = open_temp_store().await;
        let now = SAT_2027_01_02 + 14 * HOUR;

        let blk = store
            .put_resource_blackout(
                &ResourceBlackoutPutRequestV1 {
                    schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                    blackout_id: None,
                    resource: "staging-db".into(),
                    days_of_week: Vec::new(),
                    start_minute_utc: 14 * 60 + 20,
                    end_minute_utc: 15 * 60 + 4,
                    override_min_precedence: None,
                    label: Some("daily maintenance".into()),
                },
                "blk-1",
                now,
            )
            .await
            .unwrap();
        assert_eq!(blk.blackout_id, "blk-1");

        // 14:00 for 30m overlaps blackout [14:20, 15:04) -> denied, next free 15:04.
        let blocked_by_blk = store
            .reserve_resource(
                &reserve_req("staging-db", "worker-1", 30 * MIN, false),
                &ReservationCaller::Owner,
                "res-1",
                now,
            )
            .await
            .unwrap();
        assert!(!blocked_by_blk.allowed);
        assert!(!blocked_by_blk.recorded);
        assert_eq!(blocked_by_blk.blackouts.len(), 1);
        assert_eq!(
            blocked_by_blk.next_available_at_ms,
            Some(SAT_2027_01_02 + 15 * HOUR + 4 * MIN)
        );

        // 14:00 for 15m fits before 14:20 -> granted.
        let granted = store
            .reserve_resource(
                &reserve_req("staging-db", "worker-1", 15 * MIN, false),
                &ReservationCaller::Owner,
                "res-2",
                now,
            )
            .await
            .unwrap();
        assert!(granted.allowed);
        assert!(granted.recorded);
        assert_eq!(
            granted.reservation.as_ref().unwrap().reservation_id,
            "res-2"
        );

        // Second equal-precedence holder at 14:05 for 10m -> denied with current holder.
        let now2 = now + 5 * MIN;
        let denied = store
            .reserve_resource(
                &reserve_req("staging-db", "worker-2", 10 * MIN, true),
                &ReservationCaller::Owner,
                "res-3",
                now2,
            )
            .await
            .unwrap();
        assert!(!denied.allowed);
        assert_eq!(denied.conflicts.len(), 1);
        assert_eq!(denied.conflicts[0].holder, "worker-1");
        assert_eq!(
            denied.next_available_at_ms,
            Some(SAT_2027_01_02 + 15 * HOUR + 4 * MIN)
        );

        // Owner gives release-bot precedence 100 on staging-db -> preempts worker-1.
        store
            .set_resource_precedence(
                &ResourcePrecedenceSetRequestV1 {
                    schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                    resource: "staging-db".into(),
                    holder: "release-bot".into(),
                    precedence: 100,
                    note: Some("release priority".into()),
                },
                now2,
            )
            .await
            .unwrap();
        let preempt = store
            .reserve_resource(
                &reserve_req("staging-db", "release-bot", 10 * MIN, false),
                &ReservationCaller::Owner,
                "res-4",
                now2,
            )
            .await
            .unwrap();
        assert!(preempt.allowed);
        assert!(preempt.recorded);
        assert_eq!(preempt.precedence, 100);
        assert_eq!(preempt.preempted.len(), 1);
        assert_eq!(preempt.preempted[0].reservation_id, "res-2");
        assert!(preempt.replaced.is_empty());

        // Shortening own slot reports the earlier reservation in `replaced`.
        let shorter = store
            .reserve_resource(
                &reserve_req("staging-db", "release-bot", 5 * MIN, false),
                &ReservationCaller::Owner,
                "res-4b",
                now2,
            )
            .await
            .unwrap();
        assert!(shorter.allowed && shorter.recorded);
        assert_eq!(shorter.replaced.len(), 1);
        assert_eq!(shorter.replaced[0].reservation_id, "res-4");
        assert_eq!(shorter.replaced[0].ends_at_ms, now2 + 10 * MIN);

        // Owner release without --holder or --all refuses safely.
        let need_flag = store
            .release_resource_reservations(
                ResourceReleaseTarget::ByResource {
                    resource: "staging-db",
                    holder: None,
                    all: false,
                },
                &ReservationCaller::Owner,
                now2,
            )
            .await
            .unwrap();
        assert_eq!(need_flag, ResourceReleaseOutcome::HolderOrAllRequired);

        // An unrelated verified agent cannot release release-bot's reservation.
        let intruder = AgentIdV1::new("agent-intruder").unwrap();
        let forbidden = store
            .release_resource_reservations(
                ResourceReleaseTarget::ById("res-4b"),
                &ReservationCaller::VerifiedAgent(&intruder),
                now2,
            )
            .await
            .unwrap();
        assert_eq!(forbidden, ResourceReleaseOutcome::Forbidden);

        // Owner can release by ID.
        let released = store
            .release_resource_reservations(
                ResourceReleaseTarget::ById("res-4b"),
                &ReservationCaller::Owner,
                now2,
            )
            .await
            .unwrap();
        assert!(matches!(released, ResourceReleaseOutcome::Released(rows) if rows.len() == 1));

        assert!(
            store
                .remove_resource_blackout("blk-1")
                .await
                .unwrap()
                .is_some()
        );
        assert!(
            store
                .remove_resource_precedence("staging-db", "release-bot")
                .await
                .unwrap()
                .is_some()
        );
        let empty = store.list_resource_reservations(None, now2).await.unwrap();
        assert!(empty.reservations.is_empty());
        assert!(empty.blackouts.is_empty());
        assert!(empty.precedence_rules.is_empty());
    }

    #[tokio::test]
    async fn agents_use_immutable_agent_id_and_sessions_renew_and_release_only_own() {
        let (_dir, store) = open_temp_store().await;
        let now = SAT_2027_01_02 + 10 * HOUR;

        let vip_id = AgentIdV1::new("agent-vip").unwrap();
        let sneaky_id = AgentIdV1::new("agent-sneaky").unwrap();

        // Owner sets precedence by immutable AgentId and by an owner holder name.
        store
            .set_resource_precedence(
                &ResourcePrecedenceSetRequestV1 {
                    schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                    resource: "*".into(),
                    holder: "vip-bot".into(),
                    precedence: 500,
                    note: None,
                },
                now,
            )
            .await
            .unwrap();
        store
            .set_resource_precedence(
                &ResourcePrecedenceSetRequestV1 {
                    schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                    resource: "mac-mini".into(),
                    holder: "agent-vip".into(),
                    precedence: 300,
                    note: None,
                },
                now,
            )
            .await
            .unwrap();

        let first = store
            .reserve_resource(
                &reserve_req("mac-mini", "worker-a", 15 * MIN, false),
                &ReservationCaller::Owner,
                "res-a",
                now,
            )
            .await
            .unwrap();
        assert!(first.allowed);

        // Verified agent claiming holder="vip-bot" gets precedence 0 (ignores mutable holder name).
        let attempt = store
            .reserve_resource(
                &reserve_req("mac-mini", "vip-bot", 10 * MIN, false),
                &ReservationCaller::VerifiedAgent(&sneaky_id),
                "res-sneaky",
                now,
            )
            .await
            .unwrap();
        assert!(!attempt.allowed);
        assert_eq!(attempt.precedence, 0);

        // Verified agent with rule on its AgentId gets 300 consistently on reserve and list.
        let allowed = store
            .reserve_resource(
                &reserve_req("mac-mini", "any-display-name", 10 * MIN, false),
                &ReservationCaller::VerifiedAgent(&vip_id),
                "res-vip",
                now,
            )
            .await
            .unwrap();
        assert!(allowed.allowed);
        assert_eq!(allowed.precedence, 300);
        let listed = store
            .list_resource_reservations(Some("mac-mini"), now)
            .await
            .unwrap();
        assert_eq!(listed.reservations[0].precedence, 300);

        // Unverified caller on empty resource may only dry-run at precedence 0 and records nothing.
        let spoof_empty = store
            .reserve_resource(
                &reserve_req("empty-slot", "vip-bot", 15 * MIN, true),
                &ReservationCaller::Unverified,
                "res-unv",
                now,
            )
            .await
            .unwrap();
        assert!(spoof_empty.allowed);
        assert!(!spoof_empty.recorded);
        assert_eq!(spoof_empty.precedence, 0);
        let listed_empty = store
            .list_resource_reservations(Some("empty-slot"), now)
            .await
            .unwrap();
        assert!(listed_empty.reservations.is_empty());

        // Standalone VerifiedSession can reserve, renew its own slot, and release it,
        // while another VerifiedSession cannot release it.
        let s1 = store
            .reserve_resource(
                &reserve_req("session-slot", "sess-1", 10 * MIN, false),
                &ReservationCaller::VerifiedSession("sess-1"),
                "res-s1",
                now,
            )
            .await
            .unwrap();
        assert!(s1.allowed);
        let s1_renew = store
            .reserve_resource(
                &reserve_req("session-slot", "sess-1", 20 * MIN, false),
                &ReservationCaller::VerifiedSession("sess-1"),
                "res-s1b",
                now + MIN,
            )
            .await
            .unwrap();
        assert!(s1_renew.allowed);
        assert_eq!(
            store
                .release_resource_reservations(
                    ResourceReleaseTarget::ById("res-s1b"),
                    &ReservationCaller::VerifiedSession("sess-2"),
                    now + MIN,
                )
                .await
                .unwrap(),
            ResourceReleaseOutcome::Forbidden
        );
        assert!(matches!(
            store
                .release_resource_reservations(
                    ResourceReleaseTarget::ByResource {
                        resource: "session-slot",
                        holder: None,
                        all: false,
                    },
                    &ReservationCaller::VerifiedSession("sess-1"),
                    now + MIN,
                )
                .await
                .unwrap(),
            ResourceReleaseOutcome::Released(rows) if rows.len() == 1
        ));
    }

    #[tokio::test]
    async fn wildcard_listing_and_blackout_move_limit_are_enforced() {
        let (_dir, store) = open_temp_store().await;
        let now = SAT_2027_01_02 + 10 * HOUR;

        store
            .put_resource_blackout(
                &ResourceBlackoutPutRequestV1 {
                    schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                    blackout_id: Some("blk-global".into()),
                    resource: "*".into(),
                    days_of_week: vec![WeekdayV1::Fri, WeekdayV1::Mon],
                    start_minute_utc: 23 * 60,
                    end_minute_utc: 2 * 60,
                    override_min_precedence: Some(80),
                    label: Some("global freeze".into()),
                },
                "ignored",
                now,
            )
            .await
            .unwrap();
        store
            .set_resource_precedence(
                &ResourcePrecedenceSetRequestV1 {
                    schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                    resource: "*".into(),
                    holder: "ops".into(),
                    precedence: 50,
                    note: None,
                },
                now,
            )
            .await
            .unwrap();

        let global = store
            .list_resource_reservations(Some("*"), now)
            .await
            .unwrap();
        assert!(global.reservations.is_empty());
        assert_eq!(global.blackouts.len(), 1);
        assert_eq!(global.blackouts[0].blackout_id, "blk-global");
        assert_eq!(global.precedence_rules.len(), 1);

        // Fill target resource to MAX_RESOURCE_BLACKOUTS_PER_RESOURCE_V1, then reject moving blk-global into it.
        for i in 0..MAX_RESOURCE_BLACKOUTS_PER_RESOURCE_V1 {
            let start = u16::try_from(i * 10).unwrap();
            store
                .put_resource_blackout(
                    &ResourceBlackoutPutRequestV1 {
                        schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                        blackout_id: Some(format!("blk-full-{i}")),
                        resource: "full-res".into(),
                        days_of_week: Vec::new(),
                        start_minute_utc: start,
                        end_minute_utc: start + 5,
                        override_min_precedence: None,
                        label: None,
                    },
                    "ignored",
                    now,
                )
                .await
                .unwrap();
        }
        let move_err = store
            .put_resource_blackout(
                &ResourceBlackoutPutRequestV1 {
                    schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                    blackout_id: Some("blk-global".into()),
                    resource: "full-res".into(),
                    days_of_week: Vec::new(),
                    start_minute_utc: 600,
                    end_minute_utc: 610,
                    override_min_precedence: None,
                    label: None,
                },
                "ignored",
                now,
            )
            .await;
        assert!(matches!(
            move_err,
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "resource",
                ..
            })
        ));
    }

    #[tokio::test]
    async fn unverified_writes_non_owner_all_on_empty_and_active_caps_are_enforced() {
        let (_temp, store) = open_temp_store().await;
        let now = 1_798_880_000_000_i64;
        let agent = AgentIdV1::new("agent-alpha").unwrap();

        // Unverified caller cannot write a reservation, even on a free resource.
        let write_err = store
            .reserve_resource(
                &reserve_req("cap-res", "anon", 60_000, false),
                &ReservationCaller::Unverified,
                "res-unverified",
                now,
            )
            .await;
        assert!(matches!(
            write_err,
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "caller",
                ..
            })
        ));

        // Unverified caller and non-owner `--all` fail closed on empty/missing targets.
        let unverified_id = store
            .release_resource_reservations(
                ResourceReleaseTarget::ById("res-does-not-exist"),
                &ReservationCaller::Unverified,
                now,
            )
            .await
            .unwrap();
        assert_eq!(unverified_id, ResourceReleaseOutcome::Forbidden);
        let unverified_res = store
            .release_resource_reservations(
                ResourceReleaseTarget::ByResource {
                    resource: "empty-res",
                    holder: None,
                    all: false,
                },
                &ReservationCaller::Unverified,
                now,
            )
            .await
            .unwrap();
        assert_eq!(unverified_res, ResourceReleaseOutcome::Forbidden);
        let agent_all_empty = store
            .release_resource_reservations(
                ResourceReleaseTarget::ByResource {
                    resource: "empty-res",
                    holder: None,
                    all: true,
                },
                &ReservationCaller::VerifiedAgent(&agent),
                now,
            )
            .await
            .unwrap();
        assert_eq!(agent_all_empty, ResourceReleaseOutcome::Forbidden);

        // Fill cap-res to MAX_ACTIVE_RESOURCE_RESERVATIONS_PER_RESOURCE_V1 non-overlapping slots.
        for i in 0..MAX_ACTIVE_RESOURCE_RESERVATIONS_PER_RESOURCE_V1 {
            let start = now + i64::try_from(i).unwrap() * 60_000;
            let mut req = reserve_req("cap-res", "worker-cap", 30_000, false);
            req.starts_at_ms = Some(start);
            let receipt = store
                .reserve_resource(
                    &req,
                    &ReservationCaller::Owner,
                    &format!("res-cap-{i}"),
                    now,
                )
                .await
                .unwrap();
            assert!(receipt.allowed && receipt.recorded);
        }

        // Next non-overlapping slot is rejected by the per-resource cap.
        let mut overflow = reserve_req("cap-res", "worker-cap", 30_000, false);
        overflow.starts_at_ms = Some(
            now + i64::try_from(MAX_ACTIVE_RESOURCE_RESERVATIONS_PER_RESOURCE_V1).unwrap() * 60_000,
        );
        let overflow_err = store
            .reserve_resource(&overflow, &ReservationCaller::Owner, "res-cap-over", now)
            .await;
        assert!(matches!(
            overflow_err,
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "resource",
                ..
            })
        ));

        // Self-renewal replacing an existing slot at capacity still succeeds.
        let mut renew = reserve_req("cap-res", "worker-cap", 30_000, false);
        renew.starts_at_ms = Some(now);
        let renewed = store
            .reserve_resource(&renew, &ReservationCaller::Owner, "res-cap-renew", now)
            .await
            .unwrap();
        assert!(renewed.allowed && renewed.recorded);
    }
}
