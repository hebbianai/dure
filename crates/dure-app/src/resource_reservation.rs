//! Named shared-resource reservations with time windows, standing UTC blackout
//! windows, and owner-set holder precedence (#5694).
//!
//! Pure, deterministic rules with no I/O so storage adapters and future team
//! hosts evaluate conflicts, blackouts, preemption and next-available times
//! identically.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{AgentIdV1, DomainStoreErrorV1};

pub const RESOURCE_RESERVATION_SCHEMA_VERSION_V1: u16 = 1;
pub const RESOURCE_RESERVATION_CAPABILITY_V1: &str = "resource_reservation.v1";

pub const RESOURCE_RESERVATION_RESERVE_OPERATION: &str = "resource_reservation.reserve";
pub const RESOURCE_RESERVATION_RELEASE_OPERATION: &str = "resource_reservation.release";
pub const RESOURCE_RESERVATION_LIST_OPERATION: &str = "resource_reservation.list";
pub const RESOURCE_RESERVATION_BLACKOUT_PUT_OPERATION: &str = "resource_reservation.blackout_put";
pub const RESOURCE_RESERVATION_BLACKOUT_REMOVE_OPERATION: &str =
    "resource_reservation.blackout_remove";
pub const RESOURCE_RESERVATION_PRECEDENCE_SET_OPERATION: &str =
    "resource_reservation.precedence_set";
pub const RESOURCE_RESERVATION_PRECEDENCE_REMOVE_OPERATION: &str =
    "resource_reservation.precedence_remove";

pub const ALL_RESOURCES_WILDCARD: &str = "*";
pub const DEFAULT_RESOURCE_PRECEDENCE_V1: i32 = 0;
pub const MIN_RESOURCE_PRECEDENCE_V1: i32 = -1000;
pub const MAX_RESOURCE_PRECEDENCE_V1: i32 = 1000;

pub const MIN_RESOURCE_RESERVATION_DURATION_MS: i64 = 1_000;
pub const MAX_RESOURCE_RESERVATION_DURATION_MS: i64 = 7 * DAY_MS;
pub const MAX_RESOURCE_RESERVATION_ADVANCE_MS: i64 = 30 * DAY_MS;
pub const MAX_RESOURCE_RESERVATION_PAST_SKEW_MS: i64 = 60_000;
pub const NEXT_AVAILABLE_HORIZON_MS: i64 = 14 * DAY_MS;

pub const MAX_RESOURCE_NAME_BYTES: usize = 128;
pub const MAX_RESOURCE_HOLDER_BYTES: usize = 160;
pub const MAX_RESOURCE_TOKEN_BYTES: usize = 160;
pub const MAX_RESOURCE_NOTE_BYTES: usize = 512;
pub const MAX_RESOURCE_BLACKOUT_LABEL_BYTES: usize = 160;

pub const MAX_ACTIVE_RESOURCE_RESERVATIONS_PER_RESOURCE_V1: usize = 128;
pub const MAX_ACTIVE_RESOURCE_RESERVATIONS_TOTAL_V1: usize = 2048;
pub const MAX_RESOURCE_RESERVATIONS_LISTED_V1: usize = 256;
pub const MAX_RESOURCE_BLACKOUTS_PER_RESOURCE_V1: usize = 32;
pub const MAX_RESOURCE_BLACKOUTS_LISTED_V1: usize = 256;
pub const MAX_RESOURCE_PRECEDENCE_RULES_V1: usize = 256;

const MINUTE_MS: i64 = 60_000;
const DAY_MS: i64 = 24 * 60 * MINUTE_MS;
const ALL_WEEKDAYS_MASK: u8 = 0b0111_1111;

fn default_true() -> bool {
    true
}

/// UTC day of week for recurring standing blackout schedules.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum WeekdayV1 {
    Mon,
    Tue,
    Wed,
    Thu,
    Fri,
    Sat,
    Sun,
}

impl WeekdayV1 {
    pub const ALL: [Self; 7] = [
        Self::Mon,
        Self::Tue,
        Self::Wed,
        Self::Thu,
        Self::Fri,
        Self::Sat,
        Self::Sun,
    ];

    #[must_use]
    pub const fn index(self) -> u8 {
        match self {
            Self::Mon => 0,
            Self::Tue => 1,
            Self::Wed => 2,
            Self::Thu => 3,
            Self::Fri => 4,
            Self::Sat => 5,
            Self::Sun => 6,
        }
    }

    #[must_use]
    pub const fn bit(self) -> u8 {
        1 << self.index()
    }
}

/// Converts a weekday list into its canonical 7-bit mask (`0` means every day).
#[must_use]
pub fn weekdays_to_mask(days: &[WeekdayV1]) -> u8 {
    let mut mask = 0_u8;
    for day in days {
        mask |= day.bit();
    }
    if mask == ALL_WEEKDAYS_MASK { 0 } else { mask }
}

/// Converts a 7-bit mask back into sorted weekdays (`Vec::new()` means every day).
#[must_use]
pub fn mask_to_weekdays(mask: u8) -> Vec<WeekdayV1> {
    let normalized = mask & ALL_WEEKDAYS_MASK;
    if normalized == 0 || normalized == ALL_WEEKDAYS_MASK {
        return Vec::new();
    }
    WeekdayV1::ALL
        .into_iter()
        .filter(|day| (normalized & day.bit()) != 0)
        .collect()
}

/// Returns the UTC weekday index (`0 = Mon .. 6 = Sun`) for a UTC day number
/// where day `0` is `1970-01-01` (Thursday).
#[must_use]
pub fn utc_weekday_of_day(day_number: i64) -> u8 {
    // 1970-01-01 was Thursday (index 3 in Mon=0..Sun=6).
    u8::try_from((day_number + 3).rem_euclid(7)).unwrap_or(0)
}

#[must_use]
fn mask_matches_weekday(days_mask: u8, weekday_index: u8) -> bool {
    let normalized = days_mask & ALL_WEEKDAYS_MASK;
    normalized == 0 || (normalized & (1_u8 << weekday_index)) != 0
}

/// Half-open UTC timestamp interval `[starts_at_ms, ends_at_ms)`.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TimeWindowV1 {
    pub starts_at_ms: i64,
    pub ends_at_ms: i64,
}

impl TimeWindowV1 {
    #[must_use]
    pub const fn overlaps(self, other: Self) -> bool {
        self.starts_at_ms < other.ends_at_ms && other.starts_at_ms < self.ends_at_ms
    }
}

/// One persisted time-window reservation on a named resource, as returned on
/// the wire. Internal ownership provenance stays in storage.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourceReservationRecordV1 {
    pub schema_version: u16,
    pub reservation_id: String,
    pub resource: String,
    pub holder: String,
    /// Present only when the backend verified the caller's OS process as a
    /// registered Dure Agent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_id: Option<AgentIdV1>,
    pub starts_at_ms: i64,
    pub ends_at_ms: i64,
    /// Effective owner-set precedence of the holder as evaluated for this view.
    pub precedence: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl ResourceReservationRecordV1 {
    #[must_use]
    pub const fn window(&self) -> TimeWindowV1 {
        TimeWindowV1 {
            starts_at_ms: self.starts_at_ms,
            ends_at_ms: self.ends_at_ms,
        }
    }
}

/// Stored reservation paired with its backend-verified provenance for pure
/// ownership and conflict evaluation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ActiveReservationV1 {
    pub record: ResourceReservationRecordV1,
    pub owner_created: bool,
    pub verified_session_id: Option<String>,
}

/// A standing recurring UTC blackout window on one resource or `"*"` (all).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourceBlackoutRecordV1 {
    pub schema_version: u16,
    pub blackout_id: String,
    pub resource: String,
    /// Empty means every day (daily).
    #[serde(default)]
    pub days_of_week: Vec<WeekdayV1>,
    /// Start minute of the UTC day (`0..1440`).
    pub start_minute_utc: u16,
    /// End minute of the UTC day (`1..=1440`). If less than `start_minute_utc`,
    /// the window wraps across midnight UTC into the following day.
    pub end_minute_utc: u16,
    /// `None` means a hard blackout that blocks every holder. `Some(min)` lets
    /// holders with owner-set precedence `>= min` reserve through the blackout.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub override_min_precedence: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl ResourceBlackoutRecordV1 {
    #[must_use]
    pub fn days_mask(&self) -> u8 {
        weekdays_to_mask(&self.days_of_week)
    }

    #[must_use]
    pub fn applies_to_resource(&self, resource: &str) -> bool {
        self.resource == ALL_RESOURCES_WILDCARD || self.resource == resource
    }

    #[must_use]
    pub fn blocks_precedence(&self, precedence: i32) -> bool {
        self.override_min_precedence
            .is_none_or(|minimum| precedence < minimum)
    }
}

/// Owner-configured precedence rank for one holder on one resource or `"*"`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourcePrecedenceRuleV1 {
    pub schema_version: u16,
    pub resource: String,
    pub holder: String,
    pub precedence: i32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub updated_at_ms: i64,
}

/// Concrete occurrence of a standing blackout that overlaps a requested window.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourceBlackoutConflictV1 {
    pub blackout: ResourceBlackoutRecordV1,
    pub starts_at_ms: i64,
    pub ends_at_ms: i64,
}

/// Request to check or acquire a reservation on a named resource.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourceReservationRequestV1 {
    pub schema_version: u16,
    pub resource: String,
    pub holder: String,
    #[serde(default)]
    pub starts_at_ms: Option<i64>,
    #[serde(default)]
    pub ends_at_ms: Option<i64>,
    #[serde(default)]
    pub duration_ms: Option<i64>,
    #[serde(default)]
    pub dry_run: bool,
    #[serde(default = "default_true")]
    pub preempt: bool,
    #[serde(default)]
    pub note: Option<String>,
}

impl ResourceReservationRequestV1 {
    pub fn validate(&self, now_ms: i64) -> Result<TimeWindowV1, DomainStoreErrorV1> {
        if self.schema_version != RESOURCE_RESERVATION_SCHEMA_VERSION_V1 {
            return Err(invalid(
                "schemaVersion",
                "unsupported resource reservation schema",
            ));
        }
        validate_resource_name(&self.resource, false)?;
        validate_holder(&self.holder)?;
        optional_text("note", self.note.as_deref(), MAX_RESOURCE_NOTE_BYTES)?;
        resolve_window(self.starts_at_ms, self.ends_at_ms, self.duration_ms, now_ms)
    }
}

/// Request to add or update a standing blackout window (owner-only).
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourceBlackoutPutRequestV1 {
    pub schema_version: u16,
    #[serde(default)]
    pub blackout_id: Option<String>,
    pub resource: String,
    #[serde(default)]
    pub days_of_week: Vec<WeekdayV1>,
    pub start_minute_utc: u16,
    pub end_minute_utc: u16,
    #[serde(default)]
    pub override_min_precedence: Option<i32>,
    #[serde(default)]
    pub label: Option<String>,
}

impl ResourceBlackoutPutRequestV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != RESOURCE_RESERVATION_SCHEMA_VERSION_V1 {
            return Err(invalid(
                "schemaVersion",
                "unsupported resource reservation schema",
            ));
        }
        if let Some(id) = self.blackout_id.as_deref() {
            validate_id("blackoutId", id)?;
        }
        validate_resource_name(&self.resource, true)?;
        validate_blackout_minutes(self.start_minute_utc, self.end_minute_utc)?;
        if let Some(rank) = self.override_min_precedence {
            validate_precedence("overrideMinPrecedence", rank)?;
        }
        optional_text(
            "label",
            self.label.as_deref(),
            MAX_RESOURCE_BLACKOUT_LABEL_BYTES,
        )?;
        Ok(())
    }
}

/// Request to set an owner-configured precedence rule.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourcePrecedenceSetRequestV1 {
    pub schema_version: u16,
    pub resource: String,
    pub holder: String,
    pub precedence: i32,
    #[serde(default)]
    pub note: Option<String>,
}

impl ResourcePrecedenceSetRequestV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != RESOURCE_RESERVATION_SCHEMA_VERSION_V1 {
            return Err(invalid(
                "schemaVersion",
                "unsupported resource reservation schema",
            ));
        }
        validate_resource_name(&self.resource, true)?;
        validate_holder(&self.holder)?;
        validate_precedence("precedence", self.precedence)?;
        optional_text("note", self.note.as_deref(), MAX_RESOURCE_NOTE_BYTES)?;
        Ok(())
    }
}

/// Answer returned for a reserve or check request.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourceReservationReceiptV1 {
    pub schema_version: u16,
    pub allowed: bool,
    pub recorded: bool,
    pub resource: String,
    pub holder: String,
    pub precedence: i32,
    pub window: TimeWindowV1,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reservation: Option<ResourceReservationRecordV1>,
    #[serde(default)]
    pub conflicts: Vec<ResourceReservationRecordV1>,
    #[serde(default)]
    pub blackouts: Vec<ResourceBlackoutConflictV1>,
    #[serde(default)]
    pub preempted: Vec<ResourceReservationRecordV1>,
    #[serde(default)]
    pub replaced: Vec<ResourceReservationRecordV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_available_at_ms: Option<i64>,
}

/// Snapshot returned by `resource_reservation.list`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ResourceReservationListV1 {
    pub schema_version: u16,
    pub now_ms: i64,
    pub reservations: Vec<ResourceReservationRecordV1>,
    pub reservations_complete: bool,
    pub blackouts: Vec<ResourceBlackoutRecordV1>,
    pub blackouts_complete: bool,
    pub precedence_rules: Vec<ResourcePrecedenceRuleV1>,
    pub precedence_complete: bool,
}

/// Outcome of pure evaluation before applying mutations in storage.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReservationDecisionV1 {
    pub allowed: bool,
    pub window: TimeWindowV1,
    pub conflicts: Vec<ResourceReservationRecordV1>,
    pub blackouts: Vec<ResourceBlackoutConflictV1>,
    pub preempted: Vec<ResourceReservationRecordV1>,
    pub replaced: Vec<ResourceReservationRecordV1>,
    pub next_available_at_ms: Option<i64>,
}

/// Backend-verified caller identity for reservation ownership and precedence.
#[derive(Clone, Debug)]
pub enum CallerIdentityV1<'a> {
    /// Local non-agent caller verified via OS peer inspection.
    Owner { holder: &'a str, precedence: i32 },
    /// Local registered Dure Agent verified via OS peer inspection.
    VerifiedAgent {
        agent_id: &'a AgentIdV1,
        precedence: i32,
    },
    /// Local standalone Hmux session verified via OS peer inspection.
    VerifiedSession { session_id: &'a str },
    /// Caller without OS-verified local identity (SSH gateway, persistent
    /// connection, or platform without peer identity).
    Unverified,
}

impl CallerIdentityV1<'_> {
    #[must_use]
    pub const fn precedence(&self) -> i32 {
        match self {
            Self::Owner { precedence, .. } | Self::VerifiedAgent { precedence, .. } => *precedence,
            Self::VerifiedSession { .. } | Self::Unverified => DEFAULT_RESOURCE_PRECEDENCE_V1,
        }
    }
}

/// Computes effective owner-set precedence for `resource` and `identity`.
/// Resource-specific rules always beat wildcard `"*"` rules.
#[must_use]
pub fn effective_resource_precedence(
    resource: &str,
    identity: &str,
    rules: &[ResourcePrecedenceRuleV1],
) -> i32 {
    for target in [resource, ALL_RESOURCES_WILDCARD] {
        if let Some(rule) = rules
            .iter()
            .find(|rule| rule.resource == target && rule.holder == identity)
        {
            return rule.precedence;
        }
    }
    DEFAULT_RESOURCE_PRECEDENCE_V1
}

/// Whether `active` belongs to `caller` for self-renewal (or agent/session release).
#[must_use]
pub fn reservation_belongs_to_caller(
    active: &ActiveReservationV1,
    caller: &CallerIdentityV1<'_>,
) -> bool {
    match caller {
        CallerIdentityV1::Owner { holder, .. } => {
            active.owner_created
                && active.record.agent_id.is_none()
                && active.record.holder == *holder
        }
        CallerIdentityV1::VerifiedAgent { agent_id, .. } => {
            active.record.agent_id.as_ref() == Some(*agent_id)
        }
        CallerIdentityV1::VerifiedSession { session_id } => {
            !active.owner_created
                && active.record.agent_id.is_none()
                && active.verified_session_id.as_deref() == Some(*session_id)
        }
        CallerIdentityV1::Unverified => false,
    }
}

/// Expands standing blackouts that overlap `window` on `resource`, sorted by
/// start time, end time, and blackout ID.
#[must_use]
pub fn overlapping_blackouts(
    resource: &str,
    window: TimeWindowV1,
    blackouts: &[ResourceBlackoutRecordV1],
    caller_precedence: i32,
) -> Vec<ResourceBlackoutConflictV1> {
    if window.ends_at_ms <= window.starts_at_ms {
        return Vec::new();
    }
    let Some(first_day) = window.starts_at_ms.div_euclid(DAY_MS).checked_sub(1) else {
        return Vec::new();
    };
    let last_day = (window.ends_at_ms - 1).div_euclid(DAY_MS);
    let mut conflicts = Vec::new();
    for blackout in blackouts {
        if !blackout.applies_to_resource(resource) || !blackout.blocks_precedence(caller_precedence)
        {
            continue;
        }
        let mask = blackout.days_mask();
        for day in first_day..=last_day {
            if !mask_matches_weekday(mask, utc_weekday_of_day(day)) {
                continue;
            }
            if let Some(occurrence) = blackout_interval_on_day(day, blackout)
                && occurrence.overlaps(window)
            {
                conflicts.push(ResourceBlackoutConflictV1 {
                    blackout: blackout.clone(),
                    starts_at_ms: occurrence.starts_at_ms,
                    ends_at_ms: occurrence.ends_at_ms,
                });
            }
        }
    }
    conflicts.sort_by(|left, right| {
        (
            left.starts_at_ms,
            left.ends_at_ms,
            left.blackout.blackout_id.as_str(),
        )
            .cmp(&(
                right.starts_at_ms,
                right.ends_at_ms,
                right.blackout.blackout_id.as_str(),
            ))
    });
    conflicts
}

/// Pure evaluation of a reservation check or acquisition against active
/// reservations (already annotated with current effective precedence) and
/// standing blackouts.
#[must_use]
pub fn evaluate_resource_reservation(
    resource: &str,
    window: TimeWindowV1,
    caller: &CallerIdentityV1<'_>,
    preempt: bool,
    existing: &[ActiveReservationV1],
    blackouts: &[ResourceBlackoutRecordV1],
    now_ms: i64,
) -> ReservationDecisionV1 {
    let caller_precedence = caller.precedence();
    let unverified = matches!(caller, CallerIdentityV1::Unverified);
    let effective_preempt = preempt && !unverified;
    let blackout_precedence = if unverified {
        i32::MIN
    } else {
        caller_precedence
    };
    let blocking_blackouts =
        overlapping_blackouts(resource, window, blackouts, blackout_precedence);
    let mut conflicts = Vec::new();
    let mut preemptable = Vec::new();
    let mut replaced = Vec::new();

    for active in existing {
        let record = &active.record;
        if record.resource != resource || record.ends_at_ms <= now_ms {
            continue;
        }
        if !record.window().overlaps(window) {
            continue;
        }
        if reservation_belongs_to_caller(active, caller) {
            replaced.push(record.clone());
        } else if effective_preempt && caller_precedence > record.precedence {
            preemptable.push(record.clone());
        } else {
            conflicts.push(record.clone());
        }
    }

    conflicts.sort_by(|left, right| {
        (
            left.starts_at_ms,
            left.ends_at_ms,
            left.reservation_id.as_str(),
        )
            .cmp(&(
                right.starts_at_ms,
                right.ends_at_ms,
                right.reservation_id.as_str(),
            ))
    });
    preemptable.sort_by(|left, right| {
        (
            left.starts_at_ms,
            left.ends_at_ms,
            left.reservation_id.as_str(),
        )
            .cmp(&(
                right.starts_at_ms,
                right.ends_at_ms,
                right.reservation_id.as_str(),
            ))
    });
    replaced.sort_by(|left, right| {
        (
            left.starts_at_ms,
            left.ends_at_ms,
            left.reservation_id.as_str(),
        )
            .cmp(&(
                right.starts_at_ms,
                right.ends_at_ms,
                right.reservation_id.as_str(),
            ))
    });

    if blocking_blackouts.is_empty() && conflicts.is_empty() {
        return ReservationDecisionV1 {
            allowed: true,
            window,
            conflicts: Vec::new(),
            blackouts: Vec::new(),
            preempted: preemptable,
            replaced,
            next_available_at_ms: None,
        };
    }

    let search_start = window.starts_at_ms.max(now_ms);
    let next_available_at_ms = window
        .ends_at_ms
        .checked_sub(window.starts_at_ms)
        .filter(|duration_ms| *duration_ms > 0)
        .and_then(|duration_ms| search_start.checked_add(duration_ms))
        .and_then(|search_end| {
            find_next_available_window(
                resource,
                TimeWindowV1 {
                    starts_at_ms: search_start,
                    ends_at_ms: search_end,
                },
                caller,
                preempt,
                existing,
                blackouts,
                now_ms,
            )
        });

    ReservationDecisionV1 {
        allowed: false,
        window,
        conflicts,
        blackouts: blocking_blackouts,
        // Never preempt anyone when the request itself is blocked.
        preempted: Vec::new(),
        replaced: Vec::new(),
        next_available_at_ms,
    }
}

/// Finds the earliest timestamp `>= initial_window.starts_at_ms` within
/// [`NEXT_AVAILABLE_HORIZON_MS`] (and within [`MAX_RESOURCE_RESERVATION_ADVANCE_MS`]
/// from `now_ms`) where a window of `initial_window`'s duration is free of all
/// blocking reservations and non-overridable standing blackouts.
#[must_use]
pub fn find_next_available_window(
    resource: &str,
    initial_window: TimeWindowV1,
    caller: &CallerIdentityV1<'_>,
    preempt: bool,
    existing: &[ActiveReservationV1],
    blackouts: &[ResourceBlackoutRecordV1],
    now_ms: i64,
) -> Option<i64> {
    let search_start_ms = initial_window.starts_at_ms;
    let duration_ms = initial_window.ends_at_ms.checked_sub(search_start_ms)?;
    if duration_ms <= 0 {
        return None;
    }
    let max_advance_start = now_ms.checked_add(MAX_RESOURCE_RESERVATION_ADVANCE_MS)?;
    let horizon_start = search_start_ms
        .checked_add(NEXT_AVAILABLE_HORIZON_MS)?
        .min(max_advance_start);
    if search_start_ms > horizon_start {
        return None;
    }
    let horizon_end = horizon_start.checked_add(duration_ms)?;
    let caller_precedence = caller.precedence();
    let unverified = matches!(caller, CallerIdentityV1::Unverified);
    let effective_preempt = preempt && !unverified;
    let blackout_precedence = if unverified {
        i32::MIN
    } else {
        caller_precedence
    };

    let mut blockers: Vec<TimeWindowV1> = Vec::new();
    for active in existing {
        let record = &active.record;
        if record.resource != resource
            || record.ends_at_ms <= now_ms
            || record.ends_at_ms <= search_start_ms
        {
            continue;
        }
        if reservation_belongs_to_caller(active, caller) {
            continue;
        }
        if effective_preempt && caller_precedence > record.precedence {
            continue;
        }
        blockers.push(record.window());
    }

    let first_day = search_start_ms.div_euclid(DAY_MS).checked_sub(1)?;
    let last_day = (horizon_end - 1).div_euclid(DAY_MS);
    for blackout in blackouts {
        if !blackout.applies_to_resource(resource)
            || !blackout.blocks_precedence(blackout_precedence)
        {
            continue;
        }
        let mask = blackout.days_mask();
        for day in first_day..=last_day {
            if !mask_matches_weekday(mask, utc_weekday_of_day(day)) {
                continue;
            }
            if let Some(occurrence) = blackout_interval_on_day(day, blackout)
                && occurrence.ends_at_ms > search_start_ms
                && occurrence.starts_at_ms < horizon_end
            {
                blockers.push(occurrence);
            }
        }
    }

    blockers.sort_by_key(|interval| (interval.starts_at_ms, interval.ends_at_ms));
    let merged = merge_intervals(blockers);

    let mut cursor = search_start_ms;
    for blocker in merged {
        let candidate_end = cursor.checked_add(duration_ms)?;
        if blocker.ends_at_ms <= cursor {
            continue;
        }
        if blocker.starts_at_ms >= candidate_end {
            return (cursor <= horizon_start).then_some(cursor);
        }
        cursor = blocker.ends_at_ms;
        if cursor > horizon_start {
            return None;
        }
    }
    (cursor <= horizon_start).then_some(cursor)
}

fn merge_intervals(sorted: Vec<TimeWindowV1>) -> Vec<TimeWindowV1> {
    let mut merged: Vec<TimeWindowV1> = Vec::with_capacity(sorted.len());
    for interval in sorted {
        if let Some(last) = merged.last_mut()
            && interval.starts_at_ms <= last.ends_at_ms
        {
            last.ends_at_ms = last.ends_at_ms.max(interval.ends_at_ms);
            continue;
        }
        merged.push(interval);
    }
    merged
}

fn blackout_interval_on_day(day: i64, blackout: &ResourceBlackoutRecordV1) -> Option<TimeWindowV1> {
    let day_start = day.checked_mul(DAY_MS)?;
    let starts_at_ms = day_start.checked_add(i64::from(blackout.start_minute_utc) * MINUTE_MS)?;
    let end_day = if blackout.end_minute_utc > blackout.start_minute_utc {
        day
    } else {
        day.checked_add(1)?
    };
    let ends_at_ms = end_day
        .checked_mul(DAY_MS)?
        .checked_add(i64::from(blackout.end_minute_utc) * MINUTE_MS)?;
    (ends_at_ms > starts_at_ms).then_some(TimeWindowV1 {
        starts_at_ms,
        ends_at_ms,
    })
}

pub fn resolve_window(
    starts_at_ms: Option<i64>,
    ends_at_ms: Option<i64>,
    duration_ms: Option<i64>,
    now_ms: i64,
) -> Result<TimeWindowV1, DomainStoreErrorV1> {
    let start = starts_at_ms.unwrap_or(now_ms);
    let end = match (ends_at_ms, duration_ms) {
        (Some(_), Some(_)) => {
            return Err(invalid(
                "durationMs",
                "specify either durationMs or endsAtMs, not both",
            ));
        }
        (None, None) => {
            return Err(invalid("durationMs", "specify durationMs or endsAtMs"));
        }
        (Some(end), None) => end,
        (None, Some(duration)) => start
            .checked_add(duration)
            .ok_or_else(|| invalid("durationMs", "window end overflows timestamp range"))?,
    };
    if end <= start {
        return Err(invalid("endsAtMs", "must be strictly after startsAtMs"));
    }
    let duration = end
        .checked_sub(start)
        .ok_or_else(|| invalid("durationMs", "window duration overflows"))?;
    if !(MIN_RESOURCE_RESERVATION_DURATION_MS..=MAX_RESOURCE_RESERVATION_DURATION_MS)
        .contains(&duration)
    {
        return Err(invalid("durationMs", "must be between 1 second and 7 days"));
    }
    if end <= now_ms {
        return Err(invalid("endsAtMs", "must be in the future"));
    }
    if let Some(earliest) = now_ms.checked_sub(MAX_RESOURCE_RESERVATION_PAST_SKEW_MS)
        && start < earliest
    {
        return Err(invalid(
            "startsAtMs",
            "must not be more than 60 seconds in the past",
        ));
    }
    if let Some(latest) = now_ms.checked_add(MAX_RESOURCE_RESERVATION_ADVANCE_MS)
        && start > latest
    {
        return Err(invalid(
            "startsAtMs",
            "must not be more than 30 days in the future",
        ));
    }
    Ok(TimeWindowV1 {
        starts_at_ms: start,
        ends_at_ms: end,
    })
}

pub fn validate_resource_name(value: &str, allow_wildcard: bool) -> Result<(), DomainStoreErrorV1> {
    if allow_wildcard && value == ALL_RESOURCES_WILDCARD {
        return Ok(());
    }
    if value.is_empty() || value.len() > MAX_RESOURCE_NAME_BYTES {
        return Err(invalid(
            "resource",
            &format!("must contain 1 to {MAX_RESOURCE_NAME_BYTES} bytes"),
        ));
    }
    let mut chars = value.chars();
    let Some(first) = chars.next() else {
        return Err(invalid("resource", "must not be empty"));
    };
    if !first.is_ascii_alphanumeric() {
        return Err(invalid(
            "resource",
            "must start with an ASCII letter or digit",
        ));
    }
    if !chars.all(|ch| {
        ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | ':' | '/' | '@' | '+' | '-')
    }) {
        return Err(invalid(
            "resource",
            "may contain only ASCII letters, digits and . _ : / @ + -",
        ));
    }
    Ok(())
}

pub fn validate_holder(value: &str) -> Result<(), DomainStoreErrorV1> {
    text("holder", value, MAX_RESOURCE_HOLDER_BYTES)?;
    if value.trim() != value {
        return Err(invalid("holder", "must not start or end with whitespace"));
    }
    Ok(())
}

pub fn validate_blackout_minutes(
    start_minute_utc: u16,
    end_minute_utc: u16,
) -> Result<(), DomainStoreErrorV1> {
    if start_minute_utc >= 1440 {
        return Err(invalid(
            "startMinuteUtc",
            "must be between 0 and 1439 (00:00 to 23:59 UTC)",
        ));
    }
    if !(1..=1440).contains(&end_minute_utc) {
        return Err(invalid(
            "endMinuteUtc",
            "must be between 1 and 1440 (00:01 to 24:00 UTC)",
        ));
    }
    if start_minute_utc == end_minute_utc {
        return Err(invalid("endMinuteUtc", "must differ from startMinuteUtc"));
    }
    Ok(())
}

pub fn validate_precedence(field: &'static str, rank: i32) -> Result<(), DomainStoreErrorV1> {
    if !(MIN_RESOURCE_PRECEDENCE_V1..=MAX_RESOURCE_PRECEDENCE_V1).contains(&rank) {
        return Err(invalid(
            field,
            &format!(
                "must be between {MIN_RESOURCE_PRECEDENCE_V1} and {MAX_RESOURCE_PRECEDENCE_V1}"
            ),
        ));
    }
    Ok(())
}

pub fn validate_id(field: &'static str, value: &str) -> Result<(), DomainStoreErrorV1> {
    if value.is_empty()
        || value.len() > MAX_RESOURCE_TOKEN_BYTES
        || !value
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'))
    {
        return Err(invalid(
            field,
            "must contain only ASCII letters, digits, '-', '_' or '.'",
        ));
    }
    Ok(())
}

/// Deduplicates and sorts weekdays; all 7 days collapses to empty (daily).
#[must_use]
pub fn normalize_weekdays(days: &[WeekdayV1]) -> Vec<WeekdayV1> {
    let set: BTreeSet<WeekdayV1> = days.iter().copied().collect();
    if set.len() == 7 {
        Vec::new()
    } else {
        set.into_iter().collect()
    }
}

fn text(field: &'static str, value: &str, maximum: usize) -> Result<(), DomainStoreErrorV1> {
    if value.trim().is_empty() || value.len() > maximum || value.chars().any(char::is_control) {
        return Err(invalid(
            field,
            &format!("must contain 1 to {maximum} bytes of text without control characters"),
        ));
    }
    Ok(())
}

fn optional_text(
    field: &'static str,
    value: Option<&str>,
    maximum: usize,
) -> Result<(), DomainStoreErrorV1> {
    value.map_or(Ok(()), |value| text(field, value, maximum))
}

fn invalid(field: &'static str, reason: &str) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::InvalidRecord {
        field,
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: i64 = MINUTE_MS;
    const HOUR: i64 = 60 * MIN;

    // 2027-01-02T00:00:00Z is Saturday (day 20820 since 1970-01-01).
    const SAT_2027_01_02: i64 = 20_820 * DAY_MS;

    fn active_owner(
        id: &str,
        resource: &str,
        holder: &str,
        starts_at_ms: i64,
        ends_at_ms: i64,
        precedence: i32,
    ) -> ActiveReservationV1 {
        ActiveReservationV1 {
            record: ResourceReservationRecordV1 {
                schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                reservation_id: id.into(),
                resource: resource.into(),
                holder: holder.into(),
                agent_id: None,
                starts_at_ms,
                ends_at_ms,
                precedence,
                note: None,
                created_at_ms: starts_at_ms,
                updated_at_ms: starts_at_ms,
            },
            owner_created: true,
            verified_session_id: None,
        }
    }

    fn active_agent(
        id: &str,
        resource: &str,
        holder: &str,
        agent_id: &str,
        starts_at_ms: i64,
        ends_at_ms: i64,
        precedence: i32,
    ) -> ActiveReservationV1 {
        ActiveReservationV1 {
            record: ResourceReservationRecordV1 {
                schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                reservation_id: id.into(),
                resource: resource.into(),
                holder: holder.into(),
                agent_id: Some(AgentIdV1::new(agent_id).unwrap()),
                starts_at_ms,
                ends_at_ms,
                precedence,
                note: None,
                created_at_ms: starts_at_ms,
                updated_at_ms: starts_at_ms,
            },
            owner_created: false,
            verified_session_id: None,
        }
    }

    fn blackout(
        id: &str,
        resource: &str,
        days: &[WeekdayV1],
        start_minute_utc: u16,
        end_minute_utc: u16,
        override_min_precedence: Option<i32>,
    ) -> ResourceBlackoutRecordV1 {
        ResourceBlackoutRecordV1 {
            schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
            blackout_id: id.into(),
            resource: resource.into(),
            days_of_week: normalize_weekdays(days),
            start_minute_utc,
            end_minute_utc,
            override_min_precedence,
            label: Some("quiet window".into()),
            created_at_ms: 1,
            updated_at_ms: 1,
        }
    }

    fn rule(resource: &str, holder: &str, precedence: i32) -> ResourcePrecedenceRuleV1 {
        ResourcePrecedenceRuleV1 {
            schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
            resource: resource.into(),
            holder: holder.into(),
            precedence,
            note: None,
            updated_at_ms: 1,
        }
    }

    #[test]
    fn utc_weekdays_and_masks_match_calendar() {
        assert_eq!(utc_weekday_of_day(0), WeekdayV1::Thu.index());
        assert_eq!(utc_weekday_of_day(20_820), WeekdayV1::Sat.index());
        assert_eq!(utc_weekday_of_day(20_822), WeekdayV1::Mon.index());
        assert_eq!(weekdays_to_mask(&WeekdayV1::ALL), 0);
        assert_eq!(mask_to_weekdays(0), Vec::<WeekdayV1>::new());
        let mf = weekdays_to_mask(&[WeekdayV1::Fri, WeekdayV1::Mon]);
        assert_eq!(mask_to_weekdays(mf), vec![WeekdayV1::Mon, WeekdayV1::Fri]);
    }

    #[test]
    fn validates_resource_names_and_blackout_bounds() {
        for ok in ["staging-db", "shared.mac", "gpu/node-1", "svc:prod@eu+1"] {
            assert_eq!(validate_resource_name(ok, false), Ok(()), "{ok}");
        }
        assert!(validate_resource_name("*", false).is_err());
        assert_eq!(validate_resource_name("*", true), Ok(()));
        for bad in ["", "-dash", "has space", "bad\nname", "../etc"] {
            assert!(validate_resource_name(bad, true).is_err(), "{bad}");
        }
        assert_eq!(validate_blackout_minutes(860, 904), Ok(()));
        assert_eq!(validate_blackout_minutes(0, 1440), Ok(()));
        assert_eq!(validate_blackout_minutes(1380, 120), Ok(()));
        assert!(validate_blackout_minutes(60, 60).is_err());
        assert!(validate_blackout_minutes(1440, 60).is_err());
        assert!(validate_blackout_minutes(60, 0).is_err());
        assert!(validate_blackout_minutes(60, 1441).is_err());
    }

    #[test]
    fn precedence_prefers_specific_resource_over_wildcard() {
        let rules = vec![
            rule("*", "release-bot", 20),
            rule("prod", "release-bot", -5),
            rule("prod", "agent-1", 80),
        ];
        assert_eq!(
            effective_resource_precedence("staging", "release-bot", &rules),
            20
        );
        assert_eq!(effective_resource_precedence("prod", "agent-1", &rules), 80);
        assert_eq!(
            effective_resource_precedence("prod", "release-bot", &rules),
            -5
        );
        assert_eq!(
            effective_resource_precedence("prod", "other", &rules),
            DEFAULT_RESOURCE_PRECEDENCE_V1
        );
    }

    #[test]
    fn equal_precedence_blocks_overlap_and_allows_adjacent_or_self_renewal() {
        let now = SAT_2027_01_02 + 10 * HOUR;
        let held = vec![
            active_owner("res-1", "staging", "worker-a", now, now + 15 * MIN, 0),
            // Expired reservation is ignored.
            active_owner("res-old", "staging", "worker-old", now - 30 * MIN, now, 500),
        ];

        let worker_b = CallerIdentityV1::Owner {
            holder: "worker-b",
            precedence: 0,
        };
        let blocked = evaluate_resource_reservation(
            "staging",
            TimeWindowV1 {
                starts_at_ms: now + 5 * MIN,
                ends_at_ms: now + 20 * MIN,
            },
            &worker_b,
            true,
            &held,
            &[],
            now,
        );
        assert!(!blocked.allowed);
        assert_eq!(blocked.conflicts.len(), 1);
        assert_eq!(blocked.conflicts[0].holder, "worker-a");
        assert_eq!(blocked.next_available_at_ms, Some(now + 15 * MIN));

        // Back-to-back window [10:15, 10:30) does not overlap [10:00, 10:15).
        let adjacent = evaluate_resource_reservation(
            "staging",
            TimeWindowV1 {
                starts_at_ms: now + 15 * MIN,
                ends_at_ms: now + 30 * MIN,
            },
            &worker_b,
            true,
            &held,
            &[],
            now,
        );
        assert!(adjacent.allowed);

        // Same holder renewing its own overlapping reservation succeeds without conflict.
        let worker_a = CallerIdentityV1::Owner {
            holder: "worker-a",
            precedence: 0,
        };
        let renewal = evaluate_resource_reservation(
            "staging",
            TimeWindowV1 {
                starts_at_ms: now + 5 * MIN,
                ends_at_ms: now + 25 * MIN,
            },
            &worker_a,
            true,
            &held,
            &[],
            now,
        );
        assert!(renewal.allowed);
        assert_eq!(renewal.replaced.len(), 1);
        assert_eq!(renewal.replaced[0].reservation_id, "res-1");
        assert_eq!(renewal.replaced[0].ends_at_ms, now + 15 * MIN);
        assert!(renewal.preempted.is_empty());
    }

    #[test]
    fn owner_with_matching_holder_never_silently_replaces_an_agents_reservation() {
        let now = SAT_2027_01_02 + 10 * HOUR;
        let held = vec![active_agent(
            "res-agent",
            "staging",
            "bob",
            "agent-bob",
            now,
            now + 20 * MIN,
            100,
        )];
        let owner_bob = CallerIdentityV1::Owner {
            holder: "bob",
            precedence: 0,
        };
        let denied = evaluate_resource_reservation(
            "staging",
            TimeWindowV1 {
                starts_at_ms: now,
                ends_at_ms: now + 10 * MIN,
            },
            &owner_bob,
            false,
            &held,
            &[],
            now,
        );
        assert!(!denied.allowed);
        assert_eq!(denied.conflicts.len(), 1);
        assert!(denied.replaced.is_empty());

        // Verified session renews its own reservation, but unverified never replaces it.
        let sess_held = vec![ActiveReservationV1 {
            record: ResourceReservationRecordV1 {
                schema_version: RESOURCE_RESERVATION_SCHEMA_VERSION_V1,
                reservation_id: "res-sess".into(),
                resource: "staging".into(),
                holder: "sess-1".into(),
                agent_id: None,
                starts_at_ms: now,
                ends_at_ms: now + 20 * MIN,
                precedence: 0,
                note: None,
                created_at_ms: now,
                updated_at_ms: now,
            },
            owner_created: false,
            verified_session_id: Some("sess-1".into()),
        }];
        let own_sess = CallerIdentityV1::VerifiedSession {
            session_id: "sess-1",
        };
        let renewed = evaluate_resource_reservation(
            "staging",
            TimeWindowV1 {
                starts_at_ms: now + 5 * MIN,
                ends_at_ms: now + 25 * MIN,
            },
            &own_sess,
            true,
            &sess_held,
            &[],
            now,
        );
        assert!(renewed.allowed);
        assert_eq!(renewed.replaced.len(), 1);
        assert_eq!(renewed.replaced[0].reservation_id, "res-sess");

        let unverified = evaluate_resource_reservation(
            "staging",
            TimeWindowV1 {
                starts_at_ms: now + 5 * MIN,
                ends_at_ms: now + 25 * MIN,
            },
            &CallerIdentityV1::Unverified,
            true,
            &sess_held,
            &[],
            now,
        );
        assert!(!unverified.allowed);
    }

    #[test]
    fn higher_precedence_preempts_unless_disabled_or_blocked_elsewhere() {
        let now = SAT_2027_01_02 + 10 * HOUR;
        let held = vec![
            active_owner("res-low", "staging", "worker-low", now, now + 20 * MIN, 0),
            active_owner(
                "res-high",
                "staging",
                "worker-high",
                now + 15 * MIN,
                now + 30 * MIN,
                100,
            ),
        ];
        let vip = CallerIdentityV1::Owner {
            holder: "release-bot",
            precedence: 50,
        };

        // Preempts lower-precedence holder when nothing else blocks.
        let ok = evaluate_resource_reservation(
            "staging",
            TimeWindowV1 {
                starts_at_ms: now,
                ends_at_ms: now + 15 * MIN,
            },
            &vip,
            true,
            &held,
            &[],
            now,
        );
        assert!(ok.allowed);
        assert_eq!(ok.preempted.len(), 1);
        assert_eq!(ok.preempted[0].reservation_id, "res-low");

        // With preempt=false, even higher precedence is blocked instead of displacing.
        let polite = evaluate_resource_reservation(
            "staging",
            TimeWindowV1 {
                starts_at_ms: now,
                ends_at_ms: now + 15 * MIN,
            },
            &vip,
            false,
            &held,
            &[],
            now,
        );
        assert!(!polite.allowed);
        assert!(polite.preempted.is_empty());
        assert_eq!(polite.conflicts[0].reservation_id, "res-low");

        // When also overlapping an equal/higher reservation, nobody is preempted.
        let partial = evaluate_resource_reservation(
            "staging",
            TimeWindowV1 {
                starts_at_ms: now,
                ends_at_ms: now + 20 * MIN,
            },
            &vip,
            true,
            &held,
            &[],
            now,
        );
        assert!(!partial.allowed);
        assert!(partial.preempted.is_empty());
        assert_eq!(partial.conflicts.len(), 1);
        assert_eq!(partial.conflicts[0].reservation_id, "res-high");
        assert_eq!(partial.next_available_at_ms, Some(now + 30 * MIN));
    }

    #[test]
    fn daily_cross_midnight_and_overridable_blackouts_chain_with_reservations() {
        let daily = blackout("blk-daily", "svc", &[], 14 * 60 + 20, 15 * 60 + 4, None);
        let fri_night = blackout(
            "blk-fri",
            "svc",
            &[WeekdayV1::Fri],
            23 * 60,
            2 * 60,
            Some(50),
        );
        let caller = CallerIdentityV1::Owner {
            holder: "worker-1",
            precedence: 0,
        };
        let high_caller = CallerIdentityV1::Owner {
            holder: "worker-1",
            precedence: 50,
        };
        let max_caller = CallerIdentityV1::Owner {
            holder: "worker-1",
            precedence: MAX_RESOURCE_PRECEDENCE_V1,
        };

        // Saturday 01:00-01:30 UTC is inside Friday's 23:00-02:00 UTC blackout.
        let sat_0100 = SAT_2027_01_02 + HOUR;
        let denied = evaluate_resource_reservation(
            "svc",
            TimeWindowV1 {
                starts_at_ms: sat_0100,
                ends_at_ms: sat_0100 + 30 * MIN,
            },
            &caller,
            true,
            &[],
            &[daily.clone(), fri_night.clone()],
            sat_0100,
        );
        assert!(!denied.allowed);
        assert_eq!(denied.blackouts.len(), 1);
        assert_eq!(denied.blackouts[0].blackout.blackout_id, "blk-fri");
        assert_eq!(denied.next_available_at_ms, Some(SAT_2027_01_02 + 2 * HOUR));

        // Precedence 50 overrides blk-fri (override_min_precedence = Some(50)).
        let overridden = evaluate_resource_reservation(
            "svc",
            TimeWindowV1 {
                starts_at_ms: sat_0100,
                ends_at_ms: sat_0100 + 30 * MIN,
            },
            &high_caller,
            true,
            &[],
            &[daily.clone(), fri_night.clone()],
            sat_0100,
        );
        assert!(overridden.allowed);

        // Chained reservation [14:00, 14:25) + hard daily blackout [14:20, 15:04) -> next free is 15:04.
        let sat_1410 = SAT_2027_01_02 + 14 * HOUR + 10 * MIN;
        let held = vec![active_owner(
            "res-1",
            "svc",
            "other",
            SAT_2027_01_02 + 14 * HOUR,
            SAT_2027_01_02 + 14 * HOUR + 25 * MIN,
            0,
        )];
        let chained = evaluate_resource_reservation(
            "svc",
            TimeWindowV1 {
                starts_at_ms: sat_1410,
                ends_at_ms: sat_1410 + 15 * MIN,
            },
            &caller,
            true,
            &held,
            std::slice::from_ref(&daily),
            sat_1410,
        );
        assert!(!chained.allowed);
        assert_eq!(
            chained.next_available_at_ms,
            Some(SAT_2027_01_02 + 15 * HOUR + 4 * MIN)
        );

        // Hard daily blackout cannot be overridden even at max precedence.
        let hard = evaluate_resource_reservation(
            "svc",
            TimeWindowV1 {
                starts_at_ms: sat_1410,
                ends_at_ms: sat_1410 + 15 * MIN,
            },
            &max_caller,
            true,
            &[],
            &[daily],
            sat_1410,
        );
        assert!(!hard.allowed);
        assert_eq!(hard.blackouts.len(), 1);
    }

    #[test]
    fn next_available_respects_advance_limit_and_permanent_blackout() {
        let now = SAT_2027_01_02 + 10 * HOUR;
        let caller = CallerIdentityV1::Owner {
            holder: "worker-1",
            precedence: 0,
        };

        // Blocked past the 30-day advance limit -> returns None rather than an unbookable day 31+.
        let near_limit = now + MAX_RESOURCE_RESERVATION_ADVANCE_MS - HOUR;
        let held = vec![active_owner(
            "res-far",
            "svc",
            "other",
            near_limit,
            near_limit + 2 * HOUR,
            0,
        )];
        let far_denied = evaluate_resource_reservation(
            "svc",
            TimeWindowV1 {
                starts_at_ms: near_limit,
                ends_at_ms: near_limit + 30 * MIN,
            },
            &caller,
            true,
            &held,
            &[],
            now,
        );
        assert!(!far_denied.allowed);
        assert_eq!(far_denied.next_available_at_ms, None);

        let always = blackout("blk-all", "*", &[], 0, 1440, None);
        let denied = evaluate_resource_reservation(
            "anything",
            TimeWindowV1 {
                starts_at_ms: now,
                ends_at_ms: now + 10 * MIN,
            },
            &caller,
            true,
            &[],
            &[always],
            now,
        );
        assert!(!denied.allowed);
        assert_eq!(denied.next_available_at_ms, None);
    }

    #[test]
    fn unverified_caller_never_preempts_or_overrides_blackouts_and_extreme_window_does_not_panic() {
        let now = SAT_2027_01_02 + 10 * HOUR;
        let low_holder = vec![active_owner(
            "res-low",
            "svc",
            "agent-low",
            now,
            now + 20 * MIN,
            -100,
        )];
        let overridable_blackout = blackout(
            "blk-low",
            "svc",
            &[],
            10 * 60 + 20,
            10 * 60 + 40,
            Some(MIN_RESOURCE_PRECEDENCE_V1),
        );
        let decision = evaluate_resource_reservation(
            "svc",
            TimeWindowV1 {
                starts_at_ms: now,
                ends_at_ms: now + 15 * MIN,
            },
            &CallerIdentityV1::Unverified,
            true,
            &low_holder,
            std::slice::from_ref(&overridable_blackout),
            now,
        );
        assert!(!decision.allowed);
        assert_eq!(decision.conflicts.len(), 1);
        assert_eq!(decision.conflicts[0].reservation_id, "res-low");
        // Next available must skip both the -100 reservation and the overridable blackout.
        assert_eq!(decision.next_available_at_ms, Some(now + 40 * MIN));

        // Extreme window subtraction must not overflow/panic.
        let extreme = evaluate_resource_reservation(
            "svc",
            TimeWindowV1 {
                starts_at_ms: i64::MIN,
                ends_at_ms: i64::MAX,
            },
            &CallerIdentityV1::Unverified,
            true,
            &low_holder,
            &[],
            now,
        );
        assert!(!extreme.allowed);
        assert_eq!(extreme.next_available_at_ms, None);
    }
}
