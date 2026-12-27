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

/// The organization a provider login signs in to, as the provider records it
/// for that login (Claude's organization, Codex's ChatGPT workspace): the
/// boundary its work and data belong to.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderOrganizationV1 {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// The provider's name for the login's plan ("claude_max", "team").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Whose organization the plan makes it; absent for a plan Dure does not
    /// know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub kind: Option<ProviderOrganizationKindV1>,
}

/// Whose organization a login's plan makes it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderOrganizationKindV1 {
    /// An individual plan's own organization or workspace (Claude Free, Pro
    /// or Max; ChatGPT Free, Go, Plus or Pro), which no company shares.
    Personal,
    /// A company's: a team, business, enterprise or education plan.
    Company,
}

/// The account ID that names the provider's own login in a recovery group.
pub const PROVIDER_DEFAULT_ACCOUNT_ID_V1: &str = "default";

/// Accounts a person allows to share agents whatever their organizations.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRecoveryGroupV1 {
    pub name: String,
    /// Registered account IDs, and `default` for the provider's own login.
    pub accounts: Vec<String>,
}

impl ProviderRecoveryGroupV1 {
    fn names(&self, login: &AgentExecutionProfileV1) -> bool {
        let id = match login {
            AgentExecutionProfileV1::ProviderDefault => PROVIDER_DEFAULT_ACCOUNT_ID_V1,
            AgentExecutionProfileV1::CredentialReference { reference_id, .. } => reference_id,
        };
        self.accounts.iter().any(|account| account == id)
    }
}

/// Whether an agent's work may leave a login of `source`'s organization for
/// one of `target`'s without a person naming both: the same organization, or
/// both on personal plans (one implicit group, since no company owns
/// either). An organization or plan that is not known is never shared, so a
/// company's work never goes to a personal login or another company. Moves
/// to another provider follow it too (#2857); a person's groups name one
/// provider's accounts only.
#[must_use]
pub fn organizations_share(
    source: Option<&ProviderOrganizationV1>,
    target: Option<&ProviderOrganizationV1>,
) -> bool {
    match (source, target) {
        (Some(source), Some(target)) => {
            source.id == target.id
                || (source.kind == Some(ProviderOrganizationKindV1::Personal)
                    && target.kind == Some(ProviderOrganizationKindV1::Personal))
        }
        _ => false,
    }
}

/// One login on either side of a recovery move: the login an agent runs on,
/// and the organization its provider reports for it, when it reports one.
#[derive(Clone, Copy, Debug)]
pub struct ProviderRecoveryLoginV1<'a> {
    pub login: &'a AgentExecutionProfileV1,
    pub organization: Option<&'a ProviderOrganizationV1>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRecoveryUsageV1 {
    pub profile: ProviderCredentialProfileV1,
    /// The fuller of the provider's short and weekly windows, when observed.
    pub used_percent: Option<f64>,
    pub observed_at_ms: i64,
}

/// The room one look at an account found for an agent's model. It ranks
/// accounts for that agent only and is never stored as the login's usage.
#[derive(Clone, Debug, PartialEq)]
pub struct ProviderAccountRoomV1 {
    /// The fullest window that applies to the agent's model.
    pub usage: ProviderRecoveryUsageV1,
    /// `None` when the provider reports no weekly window.
    pub week: Option<ProviderAccountWeekV1>,
}

/// What makes an account's week worth using before another's.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProviderAccountWeekV1 {
    /// When what is left of the week is lost.
    pub ends_at_ms: i64,
    /// Another model's own weekly limit is used up here, and the agent's
    /// model has none: the account is of no use to work that needs the other.
    pub spares_other_model: bool,
}

impl ProviderRecoveryUsageV1 {
    /// Whether a reading from `observed_at_ms` still says what room there is.
    #[must_use]
    pub const fn is_recent(observed_at_ms: i64, now: i64) -> bool {
        observed_at_ms <= now && now - observed_at_ms <= 30 * 60 * 1000
    }
}

impl ProviderAccountWeekV1 {
    pub const LENGTH_MS: i64 = 7 * 24 * 60 * 60 * 1000;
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
    /// Accounts allowed to share agents across organizations. Absent when
    /// none, so clients that predate groups read an unchanged policy.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<ProviderRecoveryGroupV1>,
    /// Accounts of other providers: at a usage limit a Chat Agent goes on
    /// with one of them by itself once no account of its own is open
    /// (#2857). A person allows each provider once, by naming an account of
    /// it; the accounts its own policy switches between count too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub go_on_with: Vec<ProviderRecoveryAccountV1>,
    /// Enabling recovery does not automatically replay older failed work.
    pub activated_at_ms: Option<i64>,
    pub updated_at_ms: i64,
}

impl ProviderRecoveryPolicyV1 {
    /// Whether recovery may move Agents off `login` onto the listed
    /// accounts: the list names the accounts that share Agents both ways,
    /// and the provider's own login, which no list can name, shares them
    /// too. An Agent on a registered account the list leaves out stays on
    /// it unless a person turned recovery on for that Agent.
    #[must_use]
    pub fn shares(&self, login: &AgentExecutionProfileV1) -> bool {
        matches!(login, AgentExecutionProfileV1::ProviderDefault)
            || self
                .accounts
                .iter()
                .any(|account| account.profile.is_login(login))
    }

    /// Whether recovery may move an agent from `source` to `target`: both
    /// logins in one organization their provider reported, both on personal
    /// plans (one implicit group, since no company owns either), or both
    /// named in one of the policy's groups. An organization or plan that is
    /// not known is never the source's.
    #[must_use]
    pub fn may_move(
        &self,
        source: ProviderRecoveryLoginV1<'_>,
        target: ProviderRecoveryLoginV1<'_>,
    ) -> bool {
        organizations_share(source.organization, target.organization)
            || self
                .groups
                .iter()
                .any(|group| group.names(source.login) && group.names(target.login))
    }

    /// Whether any automatic recovery is on for failures from `at_ms` on.
    pub fn active_at(&self, at_ms: i64) -> bool {
        (self.enabled || self.continue_after_reset)
            && self
                .activated_at_ms
                .is_some_and(|activated| activated <= at_ms)
    }

    /// Whether a Chat Agent that stopped at a limit at `at_ms` may go on with
    /// another provider by itself.
    #[must_use]
    pub fn goes_on_at(&self, at_ms: i64) -> bool {
        !self.go_on_with.is_empty()
            && self
                .activated_at_ms
                .is_some_and(|activated| activated <= at_ms)
    }

    /// Whether a recovery plan for a failure at `failed_at_ms` is permitted:
    /// a switch to `target` needs the switch enabled and the account allowed;
    /// with no target, a same-account continuation after the reported reset
    /// needs continuing after a reset turned on. Another provider's account
    /// needs that provider allowed.
    pub fn permits(
        &self,
        failed_at_ms: i64,
        target: Option<&ProviderRecoveryAccountV1>,
        continues_after_reset: bool,
    ) -> bool {
        match target {
            Some(target) if target.profile.provider_id != self.provider_id => {
                self.goes_on_at(failed_at_ms)
                    && self
                        .go_on_with
                        .iter()
                        .any(|account| account.profile.provider_id == target.profile.provider_id)
            }
            Some(target) => {
                self.active_at(failed_at_ms)
                    && self.enabled
                    && self
                        .accounts
                        .iter()
                        .any(|account| account.profile == target.profile)
            }
            None => {
                self.active_at(failed_at_ms) && continues_after_reset && self.continue_after_reset
            }
        }
    }
}

pub(crate) fn is_false(value: &bool) -> bool {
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
    /// Requires the `account_recovery.organization_boundary.v1` capability.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub groups: Vec<ProviderRecoveryGroupV1>,
    /// Absent keeps the accounts the policy has: a client that doesn't know
    /// them, or changes something else, takes nothing back. Requires the
    /// `account_recovery.go_on_with.v1` capability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub go_on_with: Option<Vec<ProviderRecoveryAccountV1>>,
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
        let mut others = BTreeSet::new();
        for account in self.go_on_with.iter().flatten() {
            account.profile.validate()?;
            if account.profile.provider_id == self.provider_id {
                return Err(invalid("goOnWith", "names accounts of other providers"));
            }
            if !others.insert((&account.profile.provider_id, &account.profile.reference_id)) {
                return Err(invalid("goOnWith", "profile references must be unique"));
            }
        }
        let mut names = BTreeSet::new();
        for group in &self.groups {
            let name = group.name.trim();
            if name.is_empty() || name.len() > 80 || name.chars().any(char::is_control) {
                return Err(invalid("groups", "a group name must contain 1 to 80 bytes"));
            }
            if !names.insert(name) {
                return Err(invalid("groups", "group names must be unique"));
            }
            let mut members = BTreeSet::new();
            for account in &group.accounts {
                if account != PROVIDER_DEFAULT_ACCOUNT_ID_V1 {
                    AgentExecutionProfileV1::CredentialReference {
                        reference_id: account.clone(),
                        credential_generation: None,
                    }
                    .validate()?;
                }
                if !members.insert(account) {
                    return Err(invalid("groups", "a group names each account once"));
                }
            }
            if members.len() < 2 {
                return Err(invalid("groups", "a group names at least two accounts"));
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

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(groups: Vec<ProviderRecoveryGroupV1>) -> ProviderRecoveryPolicyV1 {
        ProviderRecoveryPolicyV1 {
            schema_version: 1,
            provider_id: ProviderIdV1::new("claude").unwrap(),
            revision: 1,
            enabled: true,
            accounts: Vec::new(),
            continue_after_reset: false,
            groups,
            go_on_with: Vec::new(),
            activated_at_ms: Some(1),
            updated_at_ms: 1,
        }
    }

    fn login(reference_id: &str) -> AgentExecutionProfileV1 {
        AgentExecutionProfileV1::CredentialReference {
            reference_id: reference_id.into(),
            credential_generation: Some(format!("generation-{reference_id}")),
        }
    }

    fn organization(id: &str, kind: Option<ProviderOrganizationKindV1>) -> ProviderOrganizationV1 {
        ProviderOrganizationV1 {
            id: id.into(),
            name: None,
            plan: None,
            kind,
        }
    }

    /// Same organization or two personal plans move; a company account, an
    /// unknown plan or an unknown organization moves only within a group.
    #[test]
    fn a_move_stays_within_one_organization_personal_plans_or_a_group() {
        use ProviderOrganizationKindV1::{Company, Personal};
        let personal_a = organization("personal-a", Some(Personal));
        let personal_b = organization("personal-b", Some(Personal));
        let team_a = organization("team-a", Some(Company));
        let team_b = organization("team-b", Some(Company));
        let unknown_plan = organization("console", None);
        let (source, target) = (login("source"), login("target"));
        let moves = |policy: &ProviderRecoveryPolicyV1,
                     from: Option<&ProviderOrganizationV1>,
                     to: Option<&ProviderOrganizationV1>| {
            policy.may_move(
                ProviderRecoveryLoginV1 {
                    login: &source,
                    organization: from,
                },
                ProviderRecoveryLoginV1 {
                    login: &target,
                    organization: to,
                },
            )
        };
        let ungrouped = policy(Vec::new());
        for (from, to, expected) in [
            (Some(&personal_a), Some(&personal_b), true),
            (Some(&personal_a), Some(&team_a), false),
            (Some(&team_a), Some(&personal_a), false),
            (Some(&team_a), Some(&team_b), false),
            (Some(&team_a), Some(&team_a), true),
            (Some(&unknown_plan), Some(&personal_b), false),
            (Some(&personal_a), None, false),
            (None, Some(&personal_b), false),
            (None, None, false),
        ] {
            assert_eq!(moves(&ungrouped, from, to), expected, "{from:?} -> {to:?}");
        }
        let grouped = policy(vec![ProviderRecoveryGroupV1 {
            name: "Both jobs".into(),
            accounts: vec!["source".into(), "target".into()],
        }]);
        assert!(moves(&grouped, Some(&team_a), Some(&team_b)));
        assert!(moves(&grouped, None, None));
        // The provider's own login is named `default`.
        let default = AgentExecutionProfileV1::ProviderDefault;
        let with_default = policy(vec![ProviderRecoveryGroupV1 {
            name: "Home".into(),
            accounts: vec!["default".into(), "target".into()],
        }]);
        assert!(with_default.may_move(
            ProviderRecoveryLoginV1 {
                login: &default,
                organization: Some(&team_a),
            },
            ProviderRecoveryLoginV1 {
                login: &target,
                organization: Some(&team_b),
            },
        ));
        assert!(!with_default.may_move(
            ProviderRecoveryLoginV1 {
                login: &source,
                organization: Some(&team_a),
            },
            ProviderRecoveryLoginV1 {
                login: &target,
                organization: Some(&team_b),
            },
        ));
    }

    #[test]
    fn a_group_names_at_least_two_distinct_accounts_under_a_unique_name() {
        let put = |groups: Vec<(&str, Vec<&str>)>| ProviderRecoveryPolicyPutV1 {
            schema_version: 1,
            provider_id: ProviderIdV1::new("claude").unwrap(),
            expected_revision: 0,
            idempotency_key: "groups".into(),
            enabled: true,
            accounts: Vec::new(),
            continue_after_reset: false,
            groups: groups
                .into_iter()
                .map(|(name, accounts)| ProviderRecoveryGroupV1 {
                    name: name.into(),
                    accounts: accounts.into_iter().map(str::to_owned).collect(),
                })
                .collect(),
            go_on_with: None,
        };
        assert!(
            put(vec![("Both jobs", vec!["work", "default"])])
                .validate()
                .is_ok()
        );
        for invalid in [
            vec![("Both jobs", vec!["work"])],
            vec![("Both jobs", vec!["work", "work"])],
            vec![(" ", vec!["work", "home"])],
            vec![
                ("Both jobs", vec!["work", "home"]),
                ("Both jobs", vec!["a", "b"]),
            ],
            vec![("Both jobs", vec!["work", "not an id"])],
        ] {
            assert!(put(invalid.clone()).validate().is_err(), "{invalid:?}");
        }
    }

    /// The list names the accounts that share Agents both ways: an Agent on
    /// a listed account, by any ID registered for its login, or on the
    /// provider's own login may move; one on a registered account the list
    /// leaves out stays, unless a person chose otherwise (#1490).
    #[test]
    fn only_listed_accounts_and_the_providers_own_login_share_agents() {
        use crate::{AgentRecoveryHoldV1, AgentRecoveryPinV1};
        let mut listed = policy(Vec::new());
        listed.accounts = vec![ProviderRecoveryAccountV1 {
            profile: ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: listed.provider_id.clone(),
                reference_id: "listed".into(),
                credential_generation: "generation-listed".into(),
            },
            name: "Work".into(),
        }];
        let alias = AgentExecutionProfileV1::CredentialReference {
            reference_id: "listed-alias".into(),
            credential_generation: Some("generation-listed".into()),
        };
        let default = AgentExecutionProfileV1::ProviderDefault;
        let unlisted = login("unlisted");
        for (source, shares) in [
            (login("listed"), true),
            (alias, true),
            (default, true),
            (unlisted.clone(), false),
        ] {
            assert_eq!(listed.shares(&source), shares, "{source:?}");
        }
        let pin = |pinned| AgentRecoveryPinV1 {
            pinned,
            chosen_at_ms: 1,
        };
        let kept = |pin: Option<&AgentRecoveryPinV1>, policy: Option<&ProviderRecoveryPolicyV1>| {
            AgentRecoveryHoldV1::kept(pin, policy, &unlisted)
        };
        assert_eq!(
            kept(None, Some(&listed)),
            Some(AgentRecoveryHoldV1::Unlisted)
        );
        assert_eq!(kept(Some(&pin(false)), Some(&listed)), None);
        assert_eq!(
            kept(Some(&pin(true)), Some(&listed)),
            Some(AgentRecoveryHoldV1::Pinned)
        );
        assert_eq!(kept(None, None), None, "no policy keeps nobody");
        let switching_off = ProviderRecoveryPolicyV1 {
            enabled: false,
            ..listed.clone()
        };
        assert_eq!(
            kept(None, Some(&switching_off)),
            None,
            "a policy that switches no account keeps nobody"
        );
        assert_eq!(
            AgentRecoveryHoldV1::kept(None, Some(&listed), &login("listed")),
            None
        );
    }
}
