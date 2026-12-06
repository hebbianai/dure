//! Backend-owned permission to use registered profiles for automatic recovery.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize};

use crate::{
    AgentExecutionProfileV1, DomainStoreErrorV1, DomainStoreFuture, ProviderCredentialProfileV1,
    ProviderIdV1,
};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRecoveryAccountV1 {
    pub profile: ProviderCredentialProfileV1,
    pub name: String,
}

impl ProviderRecoveryAccountV1 {
    pub fn execution_profile(&self) -> AgentExecutionProfileV1 {
        AgentExecutionProfileV1::CredentialReference {
            reference_id: self.profile.reference_id.clone(),
            credential_generation: Some(self.profile.credential_generation.clone()),
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRecoveryUsageV1 {
    pub profile: ProviderCredentialProfileV1,
    /// The fuller of the provider's short and weekly windows, when observed.
    pub used_percent: Option<f64>,
    pub observed_at_ms: i64,
}

/// A login an Agent's provider found signed out, newer than any usage
/// reading that would show it signed in again. Recovery and account pickers
/// skip it until then.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRecoverySignedOutV1 {
    pub profile: ProviderCredentialProfileV1,
    pub signed_out_at_ms: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRecoveryPolicyV1 {
    pub schema_version: u16,
    pub provider_id: ProviderIdV1,
    pub revision: u64,
    pub enabled: bool,
    pub accounts: Vec<ProviderRecoveryAccountV1>,
    /// With no allowed account left, continue the same request once when the
    /// provider's reported limit resets. Absent when off, so clients that
    /// predate it read an unchanged policy.
    #[serde(default, skip_serializing_if = "is_false")]
    pub continue_after_reset: bool,
    /// Enabling recovery does not automatically replay older failed work.
    pub activated_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

impl ProviderRecoveryPolicyV1 {
    /// Whether any automatic recovery is on for failures from `at_ms` on.
    pub fn active_at(&self, at_ms: i64) -> bool {
        (self.enabled || self.continue_after_reset)
            && self
                .activated_at_ms
                .is_some_and(|activated| activated <= at_ms)
    }

    /// Whether a recovery plan for a failure at `failed_at_ms` is permitted:
    /// a switch to `target` needs the switch enabled and the account allowed;
    /// with no target, a same-account continuation after the reported reset
    /// needs continuing after a reset turned on.
    pub fn permits(
        &self,
        failed_at_ms: i64,
        target: Option<&ProviderRecoveryAccountV1>,
        continues_after_reset: bool,
    ) -> bool {
        self.active_at(failed_at_ms)
            && match target {
                Some(target) => {
                    self.enabled
                        && self
                            .accounts
                            .iter()
                            .any(|account| account.profile == target.profile)
                }
                None => continues_after_reset && self.continue_after_reset,
            }
    }
}

fn is_false(value: &bool) -> bool {
    !value
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRecoveryPolicyPutV1 {
    pub schema_version: u16,
    pub provider_id: ProviderIdV1,
    pub expected_revision: u64,
    pub idempotency_key: String,
    pub enabled: bool,
    pub accounts: Vec<ProviderRecoveryAccountV1>,
    /// Requires the `account_recovery.continue_after_reset.v1` capability.
    #[serde(default, skip_serializing_if = "is_false")]
    pub continue_after_reset: bool,
}

impl ProviderRecoveryPolicyPutV1 {
    pub fn validate(&self) -> Result<(), DomainStoreErrorV1> {
        if self.schema_version != 1 {
            return Err(invalid(
                "schemaVersion",
                "unsupported recovery policy schema",
            ));
        }
        if self.idempotency_key.is_empty() || self.idempotency_key.len() > 160 {
            return Err(invalid("idempotencyKey", "must contain 1 to 160 bytes"));
        }
        let mut references = BTreeSet::new();
        for account in &self.accounts {
            account.profile.validate()?;
            if account.profile.provider_id != self.provider_id {
                return Err(invalid("accounts", "profile must belong to this provider"));
            }
            if !references.insert(&account.profile.reference_id) {
                return Err(invalid("accounts", "profile references must be unique"));
            }
        }
        Ok(())
    }
}

fn invalid(field: &'static str, reason: &str) -> DomainStoreErrorV1 {
    DomainStoreErrorV1::InvalidRecord {
        field,
        reason: reason.into(),
    }
}

pub trait ProviderRecoveryStore: Send + Sync {
    fn provider_recovery_policy<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
    ) -> DomainStoreFuture<'a, Option<ProviderRecoveryPolicyV1>>;

    fn put_provider_recovery_policy<'a>(
        &'a self,
        request: &'a ProviderRecoveryPolicyPutV1,
        observed_at_ms: i64,
    ) -> DomainStoreFuture<'a, ProviderRecoveryPolicyV1>;

    /// Optional telemetry improves selection; its absence never denies a try.
    fn observe_provider_recovery_usage<'a>(
        &'a self,
        observation: &'a ProviderRecoveryUsageV1,
    ) -> DomainStoreFuture<'a, ()>;

    /// The provider's logins an Agent found signed out that no later usage
    /// reading shows signed in again.
    fn provider_recovery_signed_out<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
    ) -> DomainStoreFuture<'a, Vec<ProviderRecoverySignedOutV1>>;

    /// The provider's registered logins Dure ran an Agent on, as this store
    /// records Agents' runtimes. A login missing here may open on its
    /// provider's one-time notices, which wait for a person.
    fn provider_recovery_agent_ran<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
    ) -> DomainStoreFuture<'a, Vec<ProviderCredentialProfileV1>>;
}
