//! Durable, versioned per-Run scope card (`agent_scope.v1`).
//!
//! A scope card holds an Agent's owner-authored charter — its current
//! objective, what it may decide on its own, what it must not do, and recorded
//! words from its owner — together with an immutable history of revisions.
//! Unlike Chat auto-continuation goals ([`crate::AgentGoalRecordV1`]), scope
//! cards attach directly to `agent_id`, work for both terminal Runs and Chat
//! Agents, and are editable only by the owner while readable by the Agent
//! itself and by any peer Agent working with it.

use serde::{Deserialize, Serialize};

use crate::{AgentIdV1, DomainStoreErrorV1, DomainStoreFuture};

/// Backend capability advertising per-Agent versioned scope card storage and
/// operations (`agent_scope.get`, `agent_scope.history`, `agent_scope.put`).
pub const AGENT_SCOPE_CAPABILITY_V1: &str = "agent_scope.v1";

/// Wire and stored schema version for scope card records and operations.
pub const AGENT_SCOPE_SCHEMA_VERSION_V1: u16 = 1;

pub const AGENT_SCOPE_MAX_OBJECTIVE_BYTES: usize = 16 * 1024;
pub const AGENT_SCOPE_MAX_ITEMS: usize = 64;
pub const AGENT_SCOPE_MAX_ITEM_BYTES: usize = 2 * 1024;
pub const AGENT_SCOPE_MAX_LIST_TOTAL_BYTES: usize = 32 * 1024;
pub const AGENT_SCOPE_MAX_QUOTES: usize = 64;
pub const AGENT_SCOPE_MAX_QUOTE_TEXT_BYTES: usize = 4 * 1024;
pub const AGENT_SCOPE_MAX_QUOTE_CONTEXT_BYTES: usize = 512;
pub const AGENT_SCOPE_MAX_QUOTES_TOTAL_BYTES: usize = 64 * 1024;
pub const AGENT_SCOPE_MAX_CHANGE_NOTE_BYTES: usize = 2 * 1024;
pub const AGENT_SCOPE_MAX_IDEMPOTENCY_KEY_BYTES: usize = 160;
/// Maximum JSON-encoded byte length of a single persisted scope card (128 KiB),
/// accounting for JSON escaping and metadata so any single card fits comfortably
/// within the CLI's 256 KiB backend response frame limit.
pub const AGENT_SCOPE_MAX_ENCODED_CARD_BYTES: usize = 128 * 1024;
/// Maximum combined JSON byte budget of scope cards returned in one history
/// page (192 KiB), leaving headroom under the 256 KiB CLI transport limit for
/// the backend envelope and capabilities list.
pub const AGENT_SCOPE_MAX_HISTORY_PAGE_BYTES: usize = 192 * 1024;
pub const AGENT_SCOPE_DEFAULT_HISTORY_LIMIT: u32 = 50;
pub const AGENT_SCOPE_MAX_HISTORY_LIMIT: u32 = 100;
/// Maximum JavaScript safe integer (`2^53 - 1`), ensuring stored timestamps
/// round-trip cleanly through JS/JSON clients.
pub const AGENT_SCOPE_MAX_TIMESTAMP_MS_V1: i64 = (1_i64 << 53) - 1;

/// Who a scope card request comes from when reported across a boundary such as
/// SSH. Only a person (owner) may edit a scope card.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentScopeWriterV1 {
    Person,
    Agent,
}

/// One recorded ruling or statement in the owner's own words.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentScopeQuoteV1 {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    pub recorded_at_ms: i64,
}

/// Owner quote supplied in an [`AgentScopePutRequestV1`]. Omitting
/// `recorded_at_ms` preserves an identical quote's existing timestamp or stamps
/// the revision time when new.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentScopeQuoteInputV1 {
    pub text: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recorded_at_ms: Option<i64>,
}

/// One immutable revision of an Agent's scope card.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentScopeCardV1 {
    pub schema_version: u16,
    pub agent_id: AgentIdV1,
    pub revision: u64,
    pub objective: String,
    #[serde(default)]
    pub may_decide: Vec<String>,
    #[serde(default)]
    pub must_not_do: Vec<String>,
    #[serde(default)]
    pub owner_quotes: Vec<AgentScopeQuoteV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_note: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// Owner request to create revision 1 (`expected_revision == 0`) or advance an
/// Agent's scope card from `expected_revision` to `expected_revision + 1`.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentScopePutRequestV1 {
    pub schema_version: u16,
    pub agent_id: AgentIdV1,
    pub expected_revision: u64,
    pub idempotency_key: String,
    pub objective: String,
    #[serde(default)]
    pub may_decide: Vec<String>,
    #[serde(default)]
    pub must_not_do: Vec<String>,
    #[serde(default)]
    pub owner_quotes: Vec<AgentScopeQuoteInputV1>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub change_note: Option<String>,
}

/// One page of an Agent's scope card revision history, ordered newest-first.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AgentScopeHistoryPageV1 {
    pub schema_version: u16,
    pub agent_id: AgentIdV1,
    pub current_revision: u64,
    pub revisions: Vec<AgentScopeCardV1>,
    pub has_more: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next_before_revision: Option<u64>,
}

fn invalid(field: &'static str, reason: impl Into<String>) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::InvalidRecord {
        field,
        reason: reason.into(),
    }
}

fn contains_nul(text: &str) -> bool {
    text.as_bytes().contains(&0)
}

fn validate_string_list(field: &'static str, items: &[String]) -> Result<(), DomainStoreErrorV1> {
    if items.len() > AGENT_SCOPE_MAX_ITEMS {
        return Err(invalid(
            field,
            format!("must contain at most {AGENT_SCOPE_MAX_ITEMS} items"),
        ));
    }
    let mut total_bytes = 0usize;
    for item in items {
        if item.trim().is_empty() || item.len() > AGENT_SCOPE_MAX_ITEM_BYTES || contains_nul(item) {
            return Err(invalid(
                field,
                format!(
                    "each item must contain 1 to {AGENT_SCOPE_MAX_ITEM_BYTES} bytes of non-NUL text"
                ),
            ));
        }
        total_bytes = total_bytes.saturating_add(item.len());
    }
    if total_bytes > AGENT_SCOPE_MAX_LIST_TOTAL_BYTES {
        return Err(invalid(
            field,
            format!("total text must be at most {AGENT_SCOPE_MAX_LIST_TOTAL_BYTES} bytes"),
        ));
    }
    Ok(())
}

impl AgentScopePutRequestV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != AGENT_SCOPE_SCHEMA_VERSION_V1 {
            return Err(invalid("schemaVersion", "unsupported scope schema"));
        }
        if self.idempotency_key.is_empty()
            || self.idempotency_key.len() > AGENT_SCOPE_MAX_IDEMPOTENCY_KEY_BYTES
            || contains_nul(&self.idempotency_key)
        {
            return Err(invalid(
                "idempotencyKey",
                format!("must contain 1 to {AGENT_SCOPE_MAX_IDEMPOTENCY_KEY_BYTES} bytes"),
            ));
        }
        if self.objective.trim().is_empty()
            || self.objective.len() > AGENT_SCOPE_MAX_OBJECTIVE_BYTES
            || contains_nul(&self.objective)
        {
            return Err(invalid(
                "objective",
                format!(
                    "must contain 1 to {AGENT_SCOPE_MAX_OBJECTIVE_BYTES} bytes of non-NUL text"
                ),
            ));
        }
        validate_string_list("mayDecide", &self.may_decide)?;
        validate_string_list("mustNotDo", &self.must_not_do)?;
        if self.owner_quotes.len() > AGENT_SCOPE_MAX_QUOTES {
            return Err(invalid(
                "ownerQuotes",
                format!("must contain at most {AGENT_SCOPE_MAX_QUOTES} quotes"),
            ));
        }
        let mut quotes_bytes = 0usize;
        for quote in &self.owner_quotes {
            if quote.text.trim().is_empty()
                || quote.text.len() > AGENT_SCOPE_MAX_QUOTE_TEXT_BYTES
                || contains_nul(&quote.text)
            {
                return Err(invalid(
                    "ownerQuotes",
                    format!(
                        "each quote must contain 1 to {AGENT_SCOPE_MAX_QUOTE_TEXT_BYTES} bytes of non-NUL text"
                    ),
                ));
            }
            quotes_bytes = quotes_bytes.saturating_add(quote.text.len());
            if let Some(context) = &quote.context {
                if context.trim().is_empty()
                    || context.len() > AGENT_SCOPE_MAX_QUOTE_CONTEXT_BYTES
                    || contains_nul(context)
                {
                    return Err(invalid(
                        "ownerQuotes",
                        format!(
                            "quote context must contain 1 to {AGENT_SCOPE_MAX_QUOTE_CONTEXT_BYTES} bytes of non-NUL text"
                        ),
                    ));
                }
                quotes_bytes = quotes_bytes.saturating_add(context.len());
            }
            if quote
                .recorded_at_ms
                .is_some_and(|ts| !(0..=AGENT_SCOPE_MAX_TIMESTAMP_MS_V1).contains(&ts))
            {
                return Err(invalid(
                    "ownerQuotes",
                    "quote recordedAtMs must be between 0 and 9007199254740991",
                ));
            }
        }
        if quotes_bytes > AGENT_SCOPE_MAX_QUOTES_TOTAL_BYTES {
            return Err(invalid(
                "ownerQuotes",
                format!(
                    "total quotes text must be at most {AGENT_SCOPE_MAX_QUOTES_TOTAL_BYTES} bytes"
                ),
            ));
        }
        if let Some(note) = &self.change_note
            && (note.trim().is_empty()
                || note.len() > AGENT_SCOPE_MAX_CHANGE_NOTE_BYTES
                || contains_nul(note))
        {
            return Err(invalid(
                "changeNote",
                format!(
                    "must contain 1 to {AGENT_SCOPE_MAX_CHANGE_NOTE_BYTES} bytes of non-NUL text"
                ),
            ));
        }
        Ok(())
    }
}

/// Durable store port for per-Agent versioned scope cards.
pub trait AgentScopeStore: Send + Sync {
    /// Reads the latest scope card for `agent_id`, or the exact `revision`
    /// when supplied.
    fn agent_scope<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        revision: Option<u64>,
    ) -> DomainStoreFuture<'a, Option<AgentScopeCardV1>>;

    /// Reads one newest-first page of immutable scope card revisions for
    /// `agent_id`, strictly before `before_revision` when supplied.
    fn agent_scope_history<'a>(
        &'a self,
        agent_id: &'a AgentIdV1,
        before_revision: Option<u64>,
        limit: u32,
    ) -> DomainStoreFuture<'a, AgentScopeHistoryPageV1>;

    /// Records a new scope card revision with optimistic concurrency and
    /// idempotency.
    fn put_agent_scope<'a>(
        &'a self,
        request: &'a AgentScopePutRequestV1,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, AgentScopeCardV1>;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn valid_put() -> AgentScopePutRequestV1 {
        AgentScopePutRequestV1 {
            schema_version: AGENT_SCOPE_SCHEMA_VERSION_V1,
            agent_id: AgentIdV1::new("agent-lead-1").unwrap(),
            expected_revision: 0,
            idempotency_key: "scope-init-1".into(),
            objective: "Own area triage and coordination".into(),
            may_decide: vec!["Split issues into independent slices".into()],
            must_not_do: vec!["Merge changes outside this area".into()],
            owner_quotes: vec![AgentScopeQuoteInputV1 {
                text: "Take over triage for this area".into(),
                context: Some("owner chat".into()),
                recorded_at_ms: None,
            }],
            change_note: Some("Initial scope".into()),
        }
    }

    #[test]
    fn accepts_valid_scope_put_request() {
        valid_put().validate().unwrap();
    }

    #[test]
    fn rejects_invalid_scope_fields() {
        let mut blank_objective = valid_put();
        blank_objective.objective = "   \n ".into();
        assert!(matches!(
            blank_objective.validate(),
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "objective",
                ..
            })
        ));

        let mut blank_item = valid_put();
        blank_item.may_decide.push(" ".into());
        assert!(matches!(
            blank_item.validate(),
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "mayDecide",
                ..
            })
        ));

        let mut too_many = valid_put();
        too_many.must_not_do = vec!["limit".into(); AGENT_SCOPE_MAX_ITEMS + 1];
        assert!(matches!(
            too_many.validate(),
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "mustNotDo",
                ..
            })
        ));

        let mut bad_quote_ts = valid_put();
        bad_quote_ts.owner_quotes[0].recorded_at_ms = Some(-1);
        assert!(matches!(
            bad_quote_ts.validate(),
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "ownerQuotes",
                ..
            })
        ));

        let mut huge_quote_ts = valid_put();
        huge_quote_ts.owner_quotes[0].recorded_at_ms = Some(AGENT_SCOPE_MAX_TIMESTAMP_MS_V1 + 1);
        assert!(matches!(
            huge_quote_ts.validate(),
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "ownerQuotes",
                ..
            })
        ));

        let mut blank_context = valid_put();
        blank_context.owner_quotes[0].context = Some("  ".into());
        assert!(matches!(
            blank_context.validate(),
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "ownerQuotes",
                ..
            })
        ));

        let mut blank_note = valid_put();
        blank_note.change_note = Some("".into());
        assert!(matches!(
            blank_note.validate(),
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "changeNote",
                ..
            })
        ));

        let mut nul_objective = valid_put();
        nul_objective.objective = "Own\0area".into();
        assert!(matches!(
            nul_objective.validate(),
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "objective",
                ..
            })
        ));

        let mut bad_version = valid_put();
        bad_version.schema_version = 2;
        assert!(matches!(
            bad_version.validate(),
            Err(DomainStoreErrorV1::InvalidRecord {
                field: "schemaVersion",
                ..
            })
        ));
    }
}
