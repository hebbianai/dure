//! Backend-owned permission to use registered profiles for automatic recovery.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

use crate::{
    AgentExecutionProfileV1, AgentInteractionProfileV1, DomainStoreErrorV1, DomainStoreFuture,
    ProviderCredentialProfileV1, ProviderIdV1,
};

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRecoveryAccountV1 {
    pub profile: ProviderCredentialProfileV1,
    pub name: String,
}

impl ProviderRecoveryAccountV1 {
    pub fn execution_profile(&self) -> AgentExecutionProfileV1 {
        self.profile.execution_profile()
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

/// Observed provider account identities for the logins of one provider
/// (Claude's `accountUuid`, Codex's ChatGPT `account_id`), keyed both by
/// account ID (`"default"` for the provider's own login) and by exact
/// `credential_generation`.
///
/// Only logins whose provider account could be read are present: when a
/// login's provider account cannot be known — or when an Agent holds an
/// unclaimed reference ID or a stale `credential_generation` — it is absent
/// and never counts as inside a recovery group by provider account identity.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ProviderRecoveryAccountIdentitiesV1 {
    by_account_id: BTreeMap<String, String>,
    by_generation: BTreeMap<String, String>,
}

impl ProviderRecoveryAccountIdentitiesV1 {
    /// Records the observed provider account identity for `account_id` (for
    /// example `"default"`), ignoring empty or whitespace-only values.
    pub fn insert(&mut self, account_id: impl Into<String>, provider_account: impl Into<String>) {
        let provider_account = provider_account.into();
        let trimmed = provider_account.trim();
        if !trimmed.is_empty() {
            self.by_account_id
                .insert(account_id.into(), trimmed.to_owned());
        }
    }

    /// Records the observed provider account identity for a registered
    /// profile under both its account ID and its exact credential generation.
    pub fn insert_profile(
        &mut self,
        reference_id: impl Into<String>,
        credential_generation: impl Into<String>,
        provider_account: impl Into<String>,
    ) {
        let provider_account = provider_account.into();
        let trimmed = provider_account.trim();
        if !trimmed.is_empty() {
            self.by_account_id
                .insert(reference_id.into(), trimmed.to_owned());
            self.by_generation
                .insert(credential_generation.into(), trimmed.to_owned());
        }
    }

    /// Records `provider_account` for `login` when `login` is claimed (either
    /// `ProviderDefault` or a `CredentialReference` with a generation).
    pub fn insert_login(
        &mut self,
        login: &AgentExecutionProfileV1,
        provider_account: Option<&str>,
    ) {
        let Some(trimmed) = provider_account.map(str::trim).filter(|s| !s.is_empty()) else {
            return;
        };
        match login {
            AgentExecutionProfileV1::ProviderDefault => {
                self.by_account_id.insert(
                    PROVIDER_DEFAULT_ACCOUNT_ID_V1.to_owned(),
                    trimmed.to_owned(),
                );
            }
            AgentExecutionProfileV1::CredentialReference {
                credential_generation: Some(generation),
                ..
            } => {
                self.by_generation
                    .insert(generation.clone(), trimmed.to_owned());
            }
            AgentExecutionProfileV1::CredentialReference {
                credential_generation: None,
                ..
            } => {}
        }
    }

    #[must_use]
    pub fn account_of(&self, account_id: &str) -> Option<&str> {
        self.by_account_id.get(account_id).map(String::as_str)
    }

    /// Observed provider account identity for `login`, if known. An unclaimed
    /// reference ID (without a credential generation) or a stale generation
    /// whose login could not be observed is never matched by provider account
    /// identity.
    #[must_use]
    pub fn account_for_login(
        &self,
        login: &AgentExecutionProfileV1,
        _registered: &[ProviderCredentialProfileV1],
    ) -> Option<&str> {
        match login {
            AgentExecutionProfileV1::ProviderDefault => {
                self.account_of(PROVIDER_DEFAULT_ACCOUNT_ID_V1)
            }
            AgentExecutionProfileV1::CredentialReference {
                credential_generation: Some(generation),
                ..
            } => self.by_generation.get(generation).map(String::as_str),
            AgentExecutionProfileV1::CredentialReference {
                credential_generation: None,
                ..
            } => None,
        }
    }
}

/// Accounts a person allows to share agents as a closed boundary: any
/// account named in a group shares agents only with accounts it stands in a
/// group with, whatever their organizations or plans.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderRecoveryGroupV1 {
    pub name: String,
    /// Registered account IDs, and `default` for the provider's own login.
    pub accounts: Vec<String>,
}

impl ProviderRecoveryGroupV1 {
    /// Whether this group names `login`, directly by its account ID (or
    /// `default`), through another registered ID of the same folder, or
    /// through a known observed provider account identity shared with an
    /// account named in the group. When `login`'s provider account cannot be
    /// known, it does not count as inside the group.
    #[must_use]
    pub fn names_login(
        &self,
        login: &AgentExecutionProfileV1,
        registered: &[ProviderCredentialProfileV1],
        identities: &ProviderRecoveryAccountIdentitiesV1,
    ) -> bool {
        let named_directly = match login {
            AgentExecutionProfileV1::ProviderDefault => self
                .accounts
                .iter()
                .any(|account| account == PROVIDER_DEFAULT_ACCOUNT_ID_V1),
            AgentExecutionProfileV1::CredentialReference { reference_id, .. } => {
                self.accounts.iter().any(|account| {
                    account == reference_id
                        || registered.iter().any(|profile| {
                            &profile.reference_id == account && profile.is_login(login)
                        })
                })
            }
        };
        if named_directly {
            return true;
        }
        let Some(login_account) = identities.account_for_login(login, registered) else {
            return false;
        };
        self.accounts
            .iter()
            .any(|account| identities.account_of(account) == Some(login_account))
    }
}

/// Whether a recovery policy allows an automatic move from one login to
/// another, and which boundary refused it when it does not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryMoveBoundaryV1 {
    /// Both logins stand in one recovery group, or neither is named in any
    /// group and their provider organizations share agents.
    Allowed,
    /// At least one login is named in a recovery group, and no group names
    /// both. This takes precedence over same-organization and personal-plan
    /// sharing.
    OutsideGroup,
    /// Neither login is named in any recovery group, and their organizations
    /// (or plan kinds, or an unknown one) do not share agents.
    OtherOrganization,
}

/// An account named in one or more recovery groups that is not on the
/// provider's recovery list, so automatic recovery cannot move agents to it.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UnlistedGroupAccountV1 {
    pub account_id: String,
    pub groups: Vec<String>,
}

/// One-sentence explanation for a move refused by a recovery group.
#[must_use]
pub fn outside_group_refusal(target_name: &str, source_name: &str) -> String {
    format!("{target_name} isn't in a group with {source_name}.")
}

/// One side (source or target) of a cross-provider move boundary check.
#[derive(Clone, Copy, Debug)]
pub struct CrossProviderMoveSideV1<'a> {
    pub policy: Option<&'a ProviderRecoveryPolicyV1>,
    pub registered: &'a [ProviderCredentialProfileV1],
    pub identities: &'a ProviderRecoveryAccountIdentitiesV1,
    pub login: ProviderRecoveryLoginV1<'a>,
}

/// Whether an automatic move across two providers is allowed: a login named
/// in a recovery group of its own provider shares agents only within that
/// group (which never spans providers); otherwise `organizations_share`
/// decides.
#[must_use]
pub fn cross_provider_move_boundary(
    source: CrossProviderMoveSideV1<'_>,
    target: CrossProviderMoveSideV1<'_>,
) -> RecoveryMoveBoundaryV1 {
    if source.policy.is_some_and(|policy| {
        policy.in_group(source.login.login, source.registered, source.identities)
    }) || target.policy.is_some_and(|policy| {
        policy.in_group(target.login.login, target.registered, target.identities)
    }) {
        return RecoveryMoveBoundaryV1::OutsideGroup;
    }
    if organizations_share(source.login.organization, target.login.organization) {
        RecoveryMoveBoundaryV1::Allowed
    } else {
        RecoveryMoveBoundaryV1::OtherOrganization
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
    /// When the provider says this sign-in ends (epoch ms), if known.
    pub login_expires_at_ms: Option<i64>,
}

/// Indices into a single allocation pass. Only the logins still eligible
/// after the store's exclusions can contribute to an effort decision.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderLaunchSelectionV1 {
    pub index: usize,
    pub fresh: bool,
    pub eligible: Vec<usize>,
}

/// A possible new launch, including the provider's own login when there is
/// no selected account or switching list. The reading never enters the plan.
#[derive(Clone, Debug)]
pub struct ProviderLaunchRoomV1 {
    /// Exact sign-out report superseded by a newer reading or credential
    /// on this generation. No other report or limit is affected.
    pub superseded_sign_out_at_ms: Option<i64>,
    pub provider_id: ProviderIdV1,
    pub account: Option<ProviderRecoveryAccountV1>,
    pub reading: Option<(f64, i64)>,
    pub week: Option<ProviderAccountWeekV1>,
    /// When the provider says this sign-in ends (epoch ms), if known.
    pub login_expires_at_ms: Option<i64>,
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
    /// The same for Agents in a terminal, which a person allows separately:
    /// neither list ever stands for the other.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub terminals_go_on_with: Vec<ProviderRecoveryAccountV1>,
    /// Since when `terminals_go_on_with` names an account. A terminal Agent
    /// that stopped earlier stays where it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminals_go_on_since_ms: Option<i64>,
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

    /// Whether `login` is named in any recovery group of this policy.
    #[must_use]
    pub fn in_group(
        &self,
        login: &AgentExecutionProfileV1,
        registered: &[ProviderCredentialProfileV1],
        identities: &ProviderRecoveryAccountIdentitiesV1,
    ) -> bool {
        self.groups
            .iter()
            .any(|group| group.names_login(login, registered, identities))
    }

    /// Whether recovery groups permit moving between `source` and `target`:
    /// an account named in any group shares agents only with accounts it
    /// stands in a group with; two accounts in no group are unrestricted by
    /// groups.
    #[must_use]
    pub fn group_allows(
        &self,
        registered: &[ProviderCredentialProfileV1],
        identities: &ProviderRecoveryAccountIdentitiesV1,
        source: &AgentExecutionProfileV1,
        target: &AgentExecutionProfileV1,
    ) -> bool {
        if self.in_group(source, registered, identities)
            || self.in_group(target, registered, identities)
        {
            self.groups.iter().any(|group| {
                group.names_login(source, registered, identities)
                    && group.names_login(target, registered, identities)
            })
        } else {
            true
        }
    }

    /// Ordered, deduplicated account IDs that stand in at least one recovery
    /// group with `login`, excluding `login` itself (any other ID registered
    /// for the same folder or observed to sign in to the same provider
    /// account).
    #[must_use]
    pub fn group_mates(
        &self,
        login: &AgentExecutionProfileV1,
        registered: &[ProviderCredentialProfileV1],
        identities: &ProviderRecoveryAccountIdentitiesV1,
    ) -> Vec<String> {
        let login_account = identities.account_for_login(login, registered);
        let mut seen_ids = BTreeSet::new();
        let mut seen_generations = BTreeSet::new();
        let mut mates = Vec::new();
        for group in &self.groups {
            if !group.names_login(login, registered, identities) {
                continue;
            }
            for account in &group.accounts {
                let is_self = match login {
                    AgentExecutionProfileV1::ProviderDefault => {
                        account == PROVIDER_DEFAULT_ACCOUNT_ID_V1
                    }
                    AgentExecutionProfileV1::CredentialReference { reference_id, .. } => {
                        account == reference_id
                            || registered.iter().any(|profile| {
                                &profile.reference_id == account && profile.is_login(login)
                            })
                    }
                } || login_account
                    .is_some_and(|same| identities.account_of(account) == Some(same));
                if is_self || !seen_ids.insert(account.clone()) {
                    continue;
                }
                if let Some(generation) = registered
                    .iter()
                    .find(|profile| &profile.reference_id == account)
                    .map(|profile| profile.credential_generation.as_str())
                    && !seen_generations.insert(generation.to_owned())
                {
                    continue;
                }
                mates.push(account.clone());
            }
        }
        mates
    }

    /// Whether `account_id` is on this policy's recovery list (matching by ID,
    /// another registered ID of the same folder via `registered`, or another
    /// listed folder observed to sign in to the same provider account via
    /// `identities`). The provider's own login (`default`) is never on the
    /// recovery list.
    #[must_use]
    pub fn is_account_listed(
        &self,
        account_id: &str,
        registered: &[ProviderCredentialProfileV1],
        identities: &ProviderRecoveryAccountIdentitiesV1,
    ) -> bool {
        if account_id == PROVIDER_DEFAULT_ACCOUNT_ID_V1 {
            return false;
        }
        let generation = registered
            .iter()
            .find(|profile| profile.reference_id == account_id)
            .map(|profile| profile.credential_generation.clone());
        let candidate = AgentExecutionProfileV1::CredentialReference {
            reference_id: account_id.to_owned(),
            credential_generation: generation,
        };
        if self
            .accounts
            .iter()
            .any(|listed| listed.profile.is_login(&candidate))
        {
            return true;
        }
        let Some(target_account) = identities.account_of(account_id) else {
            return false;
        };
        self.accounts.iter().any(|listed| {
            identities.account_for_login(&listed.execution_profile(), registered)
                == Some(target_account)
        })
    }

    /// Account IDs named in this policy's groups that are not on its recovery
    /// list (excluding `default`, which no recovery list can name), in group
    /// order.
    #[must_use]
    pub fn unlisted_group_accounts(
        &self,
        registered: &[ProviderCredentialProfileV1],
    ) -> Vec<UnlistedGroupAccountV1> {
        let no_identities = ProviderRecoveryAccountIdentitiesV1::default();
        let mut out: Vec<UnlistedGroupAccountV1> = Vec::new();
        for group in &self.groups {
            for account in &group.accounts {
                if account == PROVIDER_DEFAULT_ACCOUNT_ID_V1
                    || self.is_account_listed(account, registered, &no_identities)
                {
                    continue;
                }
                if let Some(existing) = out.iter_mut().find(|entry| entry.account_id == *account) {
                    if !existing.groups.iter().any(|name| name == &group.name) {
                        existing.groups.push(group.name.clone());
                    }
                } else {
                    out.push(UnlistedGroupAccountV1 {
                        account_id: account.clone(),
                        groups: vec![group.name.clone()],
                    });
                }
            }
        }
        out
    }

    /// Whether recovery may move an agent from `source` to `target`, and
    /// which boundary refuses when it may not. An account named in a group
    /// shares agents only with accounts it stands in a group with, before
    /// same-organization and personal-plan rules. Two logins in no group
    /// follow `organizations_share`.
    #[must_use]
    pub fn move_boundary_with(
        &self,
        registered: &[ProviderCredentialProfileV1],
        identities: &ProviderRecoveryAccountIdentitiesV1,
        source: ProviderRecoveryLoginV1<'_>,
        target: ProviderRecoveryLoginV1<'_>,
    ) -> RecoveryMoveBoundaryV1 {
        if self.in_group(source.login, registered, identities)
            || self.in_group(target.login, registered, identities)
        {
            if self.groups.iter().any(|group| {
                group.names_login(source.login, registered, identities)
                    && group.names_login(target.login, registered, identities)
            }) {
                RecoveryMoveBoundaryV1::Allowed
            } else {
                RecoveryMoveBoundaryV1::OutsideGroup
            }
        } else if organizations_share(source.organization, target.organization) {
            RecoveryMoveBoundaryV1::Allowed
        } else {
            RecoveryMoveBoundaryV1::OtherOrganization
        }
    }

    /// See [`Self::move_boundary_with`], without login-alias or provider
    /// account identity resolution.
    #[must_use]
    pub fn move_boundary(
        &self,
        source: ProviderRecoveryLoginV1<'_>,
        target: ProviderRecoveryLoginV1<'_>,
    ) -> RecoveryMoveBoundaryV1 {
        self.move_boundary_with(
            &[],
            &ProviderRecoveryAccountIdentitiesV1::default(),
            source,
            target,
        )
    }

    /// Whether recovery may move an agent from `source` to `target`,
    /// resolving login aliases through `registered` and provider account
    /// identities through `identities`.
    #[must_use]
    pub fn may_move_with(
        &self,
        registered: &[ProviderCredentialProfileV1],
        identities: &ProviderRecoveryAccountIdentitiesV1,
        source: ProviderRecoveryLoginV1<'_>,
        target: ProviderRecoveryLoginV1<'_>,
    ) -> bool {
        self.move_boundary_with(registered, identities, source, target)
            == RecoveryMoveBoundaryV1::Allowed
    }

    /// Whether recovery may move an agent from `source` to `target`: a
    /// recovery group is a boundary before organization and personal-plan
    /// rules; logins in no group share agents within one organization or
    /// between two personal plans.
    #[must_use]
    pub fn may_move(
        &self,
        source: ProviderRecoveryLoginV1<'_>,
        target: ProviderRecoveryLoginV1<'_>,
    ) -> bool {
        self.move_boundary(source, target) == RecoveryMoveBoundaryV1::Allowed
    }

    /// Whether any automatic recovery is on for failures from `at_ms` on.
    pub fn active_at(&self, at_ms: i64) -> bool {
        (self.enabled || self.continue_after_reset)
            && self
                .activated_at_ms
                .is_some_and(|activated| activated <= at_ms)
    }

    /// The accounts of other providers that an Agent in this view may go on
    /// with by itself: the one place that decides which list counts.
    #[must_use]
    pub fn goes_on_with(&self, view: AgentInteractionProfileV1) -> &[ProviderRecoveryAccountV1] {
        match view {
            AgentInteractionProfileV1::StructuredProtocol => &self.go_on_with,
            AgentInteractionProfileV1::NativeCli => &self.terminals_go_on_with,
        }
    }

    /// Whether an Agent in this view that stopped at a limit at `at_ms` may
    /// go on with another provider by itself.
    #[must_use]
    pub fn goes_on_at(&self, view: AgentInteractionProfileV1, at_ms: i64) -> bool {
        let since = match view {
            AgentInteractionProfileV1::StructuredProtocol => self.activated_at_ms,
            AgentInteractionProfileV1::NativeCli => self.terminals_go_on_since_ms,
        };
        !self.goes_on_with(view).is_empty() && since.is_some_and(|since| since <= at_ms)
    }

    /// Whether a recovery plan for a failure at `failed_at_ms` is permitted:
    /// a switch to `target` needs the switch enabled and the account allowed;
    /// with no target, a same-account continuation after the reported reset
    /// needs continuing after a reset turned on. Another provider's account
    /// needs that provider allowed.
    pub fn permits(
        &self,
        view: AgentInteractionProfileV1,
        failed_at_ms: i64,
        target: Option<&ProviderRecoveryAccountV1>,
        continues_after_reset: bool,
    ) -> bool {
        match target {
            Some(target) if target.profile.provider_id != self.provider_id => {
                self.goes_on_at(view, failed_at_ms)
                    && self
                        .goes_on_with(view)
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
    /// Absent keeps what the policy has, except the accounts this request
    /// takes out of `go_on_with`, and all of them when it leaves none there: a
    /// client that doesn't know this list must not leave on what it can't
    /// show. Requires the `account_recovery.terminals_go_on_with.v1` capability.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub terminals_go_on_with: Option<Vec<ProviderRecoveryAccountV1>>,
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
        for (field, accounts) in [
            ("goOnWith", &self.go_on_with),
            ("terminalsGoOnWith", &self.terminals_go_on_with),
        ] {
            let mut others = BTreeSet::new();
            for account in accounts.iter().flatten() {
                account.profile.validate()?;
                if account.profile.provider_id == self.provider_id {
                    return Err(invalid(field, "names accounts of other providers"));
                }
                if !others.insert((&account.profile.provider_id, &account.profile.reference_id)) {
                    return Err(invalid(field, "profile references must be unique"));
                }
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

    /// The provider's logins whose newest stored usage or reported limit is
    /// exhausted (`>= 100%`): at `observed_at_ms`, by the freshness rule of
    /// recovery account selection, or without a time however old it is.
    fn provider_recovery_exhausted<'a>(
        &'a self,
        provider_id: &'a ProviderIdV1,
        observed_at_ms: Option<i64>,
    ) -> DomainStoreFuture<'a, Vec<ProviderCredentialProfileV1>>;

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
            terminals_go_on_with: Vec::new(),
            terminals_go_on_since_ms: None,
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

    /// A recovery group is a closed boundary before same-organization and
    /// two-personal-plans rules: table over groups × organizations × plan
    /// kinds, plus alias resolution, cross-provider moves, group mates and
    /// unlisted group accounts (#4643).
    #[test]
    fn recovery_group_boundary_table_over_groups_organizations_and_plan_kinds() {
        use ProviderOrganizationKindV1::{Company, Personal};
        use RecoveryMoveBoundaryV1::{Allowed, OtherOrganization, OutsideGroup};

        let personal_a = organization("personal-a", Some(Personal));
        let personal_b = organization("personal-b", Some(Personal));
        let team_a = organization("team-a", Some(Company));
        let team_b = organization("team-b", Some(Company));
        let unknown_plan = organization("console", None);

        let (source, target) = (login("acc-a"), login("acc-c"));
        let org_pairs: [(
            &str,
            Option<&ProviderOrganizationV1>,
            Option<&ProviderOrganizationV1>,
            RecoveryMoveBoundaryV1,
        ); 10] = [
            (
                "two personal",
                Some(&personal_a),
                Some(&personal_b),
                Allowed,
            ),
            (
                "same personal",
                Some(&personal_a),
                Some(&personal_a),
                Allowed,
            ),
            ("same company", Some(&team_a), Some(&team_a), Allowed),
            (
                "two companies",
                Some(&team_a),
                Some(&team_b),
                OtherOrganization,
            ),
            (
                "personal to company",
                Some(&personal_a),
                Some(&team_a),
                OtherOrganization,
            ),
            (
                "company to personal",
                Some(&team_a),
                Some(&personal_a),
                OtherOrganization,
            ),
            (
                "unknown plan to personal",
                Some(&unknown_plan),
                Some(&personal_b),
                OtherOrganization,
            ),
            (
                "personal to unknown org",
                Some(&personal_a),
                None,
                OtherOrganization,
            ),
            (
                "unknown org to personal",
                None,
                Some(&personal_b),
                OtherOrganization,
            ),
            ("both unknown org", None, None, OtherOrganization),
        ];

        let group_configs: [(
            &str,
            Vec<ProviderRecoveryGroupV1>,
            Option<RecoveryMoveBoundaryV1>,
        ); 6] = [
            ("ungrouped", vec![], None),
            (
                "both in same group",
                vec![ProviderRecoveryGroupV1 {
                    name: "Org X".into(),
                    accounts: vec!["acc-a".into(), "acc-c".into()],
                }],
                Some(Allowed),
            ),
            (
                "source in group without target",
                vec![ProviderRecoveryGroupV1 {
                    name: "Org X".into(),
                    accounts: vec!["acc-a".into(), "acc-b".into()],
                }],
                Some(OutsideGroup),
            ),
            (
                "target in group without source",
                vec![ProviderRecoveryGroupV1 {
                    name: "Org Y".into(),
                    accounts: vec!["acc-c".into(), "acc-d".into()],
                }],
                Some(OutsideGroup),
            ),
            (
                "source and target in separate groups",
                vec![
                    ProviderRecoveryGroupV1 {
                        name: "Org X".into(),
                        accounts: vec!["acc-a".into(), "acc-b".into()],
                    },
                    ProviderRecoveryGroupV1 {
                        name: "Org Y".into(),
                        accounts: vec!["acc-c".into(), "acc-d".into()],
                    },
                ],
                Some(OutsideGroup),
            ),
            (
                "chained through shared mate does not join source and target",
                vec![
                    ProviderRecoveryGroupV1 {
                        name: "G1".into(),
                        accounts: vec!["acc-a".into(), "acc-b".into()],
                    },
                    ProviderRecoveryGroupV1 {
                        name: "G2".into(),
                        accounts: vec!["acc-b".into(), "acc-c".into()],
                    },
                ],
                Some(OutsideGroup),
            ),
        ];

        for (group_case, groups, forced) in &group_configs {
            let p = policy(groups.clone());
            for (org_case, from, to, ungrouped_expected) in &org_pairs {
                let expected = forced.unwrap_or(*ungrouped_expected);
                let actual = p.move_boundary(
                    ProviderRecoveryLoginV1 {
                        login: &source,
                        organization: *from,
                    },
                    ProviderRecoveryLoginV1 {
                        login: &target,
                        organization: *to,
                    },
                );
                assert_eq!(actual, expected, "group={group_case} org={org_case}");
                assert_eq!(
                    p.may_move(
                        ProviderRecoveryLoginV1 {
                            login: &source,
                            organization: *from,
                        },
                        ProviderRecoveryLoginV1 {
                            login: &target,
                            organization: *to,
                        },
                    ),
                    expected == Allowed,
                    "may_move group={group_case} org={org_case}"
                );
            }
        }

        // Another registered ID of the same login obeys the group boundary.
        let registered = vec![
            ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new("claude").unwrap(),
                reference_id: "acc-a".into(),
                credential_generation: "gen-a".into(),
            },
            ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new("claude").unwrap(),
                reference_id: "acc-a-alias".into(),
                credential_generation: "gen-a".into(),
            },
            ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new("claude").unwrap(),
                reference_id: "acc-b".into(),
                credential_generation: "gen-b".into(),
            },
            ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new("claude").unwrap(),
                reference_id: "acc-c".into(),
                credential_generation: "gen-c".into(),
            },
        ];
        let grouped = policy(vec![ProviderRecoveryGroupV1 {
            name: "Org X".into(),
            accounts: vec!["acc-a".into(), "acc-b".into()],
        }]);
        let alias_a = AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-a-alias".into(),
            credential_generation: Some("gen-a".into()),
        };
        let login_b = AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-b".into(),
            credential_generation: Some("gen-b".into()),
        };
        let login_c = AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-c".into(),
            credential_generation: Some("gen-c".into()),
        };
        let no_identities = ProviderRecoveryAccountIdentitiesV1::default();
        assert_eq!(
            grouped.move_boundary_with(
                &registered,
                &no_identities,
                ProviderRecoveryLoginV1 {
                    login: &alias_a,
                    organization: Some(&personal_a),
                },
                ProviderRecoveryLoginV1 {
                    login: &login_c,
                    organization: Some(&personal_b),
                },
            ),
            OutsideGroup
        );
        assert_eq!(
            grouped.move_boundary_with(
                &registered,
                &no_identities,
                ProviderRecoveryLoginV1 {
                    login: &alias_a,
                    organization: Some(&personal_a),
                },
                ProviderRecoveryLoginV1 {
                    login: &login_b,
                    organization: Some(&team_a),
                },
            ),
            Allowed
        );
        assert_eq!(
            grouped.group_mates(&alias_a, &registered, &no_identities),
            vec!["acc-b"]
        );

        // Cross-provider moves refuse whenever either side is in a group.
        assert_eq!(
            cross_provider_move_boundary(
                CrossProviderMoveSideV1 {
                    policy: Some(&grouped),
                    registered: &registered,
                    identities: &no_identities,
                    login: ProviderRecoveryLoginV1 {
                        login: &alias_a,
                        organization: Some(&personal_a),
                    },
                },
                CrossProviderMoveSideV1 {
                    policy: None,
                    registered: &[],
                    identities: &no_identities,
                    login: ProviderRecoveryLoginV1 {
                        login: &login_c,
                        organization: Some(&personal_b),
                    },
                },
            ),
            OutsideGroup
        );
        assert_eq!(
            cross_provider_move_boundary(
                CrossProviderMoveSideV1 {
                    policy: None,
                    registered: &[],
                    identities: &no_identities,
                    login: ProviderRecoveryLoginV1 {
                        login: &login_c,
                        organization: Some(&personal_b),
                    },
                },
                CrossProviderMoveSideV1 {
                    policy: Some(&grouped),
                    registered: &registered,
                    identities: &no_identities,
                    login: ProviderRecoveryLoginV1 {
                        login: &alias_a,
                        organization: Some(&personal_a),
                    },
                },
            ),
            OutsideGroup
        );
        assert_eq!(
            cross_provider_move_boundary(
                CrossProviderMoveSideV1 {
                    policy: None,
                    registered: &[],
                    identities: &no_identities,
                    login: ProviderRecoveryLoginV1 {
                        login: &login_c,
                        organization: Some(&personal_a),
                    },
                },
                CrossProviderMoveSideV1 {
                    policy: None,
                    registered: &[],
                    identities: &no_identities,
                    login: ProviderRecoveryLoginV1 {
                        login: &login_b,
                        organization: Some(&personal_b),
                    },
                },
            ),
            Allowed
        );
        assert_eq!(
            outside_group_refusal("Account C", "Account A"),
            "Account C isn't in a group with Account A."
        );

        // Provider account identity: `default` and a separate registered
        // folder signed in to the same provider account as `acc-a` both count
        // as `acc-a` inside the group; when a login's account cannot be known,
        // it does not count as inside the group (#4643).
        let login_a2 = AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-a2".into(),
            credential_generation: Some("gen-a2".into()),
        };
        let mut registered_with_a2 = registered.clone();
        registered_with_a2.push(ProviderCredentialProfileV1 {
            schema_version: 1,
            provider_id: ProviderIdV1::new("claude").unwrap(),
            reference_id: "acc-a2".into(),
            credential_generation: "gen-a2".into(),
        });
        let mut identities = ProviderRecoveryAccountIdentitiesV1::default();
        identities.insert("default", "provider-acct-a");
        identities.insert_profile("acc-a", "gen-a", "provider-acct-a");
        identities.insert_profile("acc-a2", "gen-a2", "provider-acct-a");
        identities.insert_profile("acc-b", "gen-b", "provider-acct-b");
        identities.insert_profile("acc-c", "gen-c", "provider-acct-c");
        for same_as_a in [&AgentExecutionProfileV1::ProviderDefault, &login_a2] {
            assert_eq!(
                grouped.move_boundary_with(
                    &registered_with_a2,
                    &identities,
                    ProviderRecoveryLoginV1 {
                        login: same_as_a,
                        organization: Some(&personal_a),
                    },
                    ProviderRecoveryLoginV1 {
                        login: &login_b,
                        organization: Some(&team_a),
                    },
                ),
                Allowed
            );
            assert_eq!(
                grouped.move_boundary_with(
                    &registered_with_a2,
                    &identities,
                    ProviderRecoveryLoginV1 {
                        login: same_as_a,
                        organization: Some(&personal_a),
                    },
                    ProviderRecoveryLoginV1 {
                        login: &login_c,
                        organization: Some(&personal_b),
                    },
                ),
                OutsideGroup
            );
            assert_eq!(
                grouped.move_boundary_with(
                    &registered_with_a2,
                    &identities,
                    ProviderRecoveryLoginV1 {
                        login: &login_c,
                        organization: Some(&personal_b),
                    },
                    ProviderRecoveryLoginV1 {
                        login: same_as_a,
                        organization: Some(&personal_a),
                    },
                ),
                OutsideGroup
            );
            assert_eq!(
                cross_provider_move_boundary(
                    CrossProviderMoveSideV1 {
                        policy: Some(&grouped),
                        registered: &registered_with_a2,
                        identities: &identities,
                        login: ProviderRecoveryLoginV1 {
                            login: same_as_a,
                            organization: Some(&personal_a),
                        },
                    },
                    CrossProviderMoveSideV1 {
                        policy: None,
                        registered: &[],
                        identities: &no_identities,
                        login: ProviderRecoveryLoginV1 {
                            login: &login_c,
                            organization: Some(&personal_b),
                        },
                    },
                ),
                OutsideGroup
            );
            assert_eq!(
                grouped.group_mates(same_as_a, &registered_with_a2, &identities),
                vec!["acc-b"]
            );
        }
        // A stale credential_generation or unclaimed reference_id must not
        // inherit the newly registered generation's provider account identity.
        let stale_a2 = AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-a2".into(),
            credential_generation: Some("gen-old".into()),
        };
        let unclaimed_a2 = AgentExecutionProfileV1::CredentialReference {
            reference_id: "acc-a2".into(),
            credential_generation: None,
        };
        assert!(!grouped.in_group(&stale_a2, &registered_with_a2, &identities));
        assert!(!grouped.in_group(&unclaimed_a2, &registered_with_a2, &identities));
        // `is_account_listed` recognizes a separate folder signed in to the
        // same provider account as a group mate.
        let mut listed_b2 = grouped.clone();
        listed_b2.accounts = vec![ProviderRecoveryAccountV1 {
            profile: ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: ProviderIdV1::new("claude").unwrap(),
                reference_id: "acc-b2".into(),
                credential_generation: "gen-b2".into(),
            },
            name: "Account B2".into(),
        }];
        let mut with_b2 = identities.clone();
        with_b2.insert_profile("acc-b2", "gen-b2", "provider-acct-b");
        assert!(listed_b2.is_account_listed("acc-b", &registered_with_a2, &with_b2));
        assert!(!listed_b2.is_account_listed("acc-b", &registered_with_a2, &no_identities));

        // Unknown provider account identity never counts as inside the group.
        let mut without_default = ProviderRecoveryAccountIdentitiesV1::default();
        without_default.insert_profile("acc-a", "gen-a", "provider-acct-a");
        without_default.insert_profile("acc-b", "gen-b", "provider-acct-b");
        assert!(!grouped.in_group(
            &AgentExecutionProfileV1::ProviderDefault,
            &registered_with_a2,
            &without_default,
        ));
        assert!(!grouped.in_group(
            &AgentExecutionProfileV1::ProviderDefault,
            &registered_with_a2,
            &no_identities,
        ));
        assert_eq!(
            grouped.move_boundary_with(
                &registered_with_a2,
                &without_default,
                ProviderRecoveryLoginV1 {
                    login: &AgentExecutionProfileV1::ProviderDefault,
                    organization: Some(&personal_a),
                },
                ProviderRecoveryLoginV1 {
                    login: &login_b,
                    organization: Some(&personal_b),
                },
            ),
            OutsideGroup
        );

        // Unlisted group accounts exclude `default` and accounts listed under
        // an alias ID of the same login.
        let mut with_accounts = policy(vec![
            ProviderRecoveryGroupV1 {
                name: "Org X".into(),
                accounts: vec!["acc-a".into(), "acc-b".into(), "default".into()],
            },
            ProviderRecoveryGroupV1 {
                name: "Backup".into(),
                accounts: vec!["acc-b".into(), "acc-c".into()],
            },
        ]);
        with_accounts.accounts = vec![ProviderRecoveryAccountV1 {
            profile: registered[1].clone(), // acc-a-alias (same login as acc-a)
            name: "Account A".into(),
        }];
        assert_eq!(
            with_accounts.unlisted_group_accounts(&registered),
            vec![
                UnlistedGroupAccountV1 {
                    account_id: "acc-b".into(),
                    groups: vec!["Org X".into(), "Backup".into()],
                },
                UnlistedGroupAccountV1 {
                    account_id: "acc-c".into(),
                    groups: vec!["Backup".into()],
                },
            ]
        );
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
            terminals_go_on_with: None,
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
