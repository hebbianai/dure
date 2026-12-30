//! Per-project allowed account sets (#4643, #3734).
//!
//! One decision owner governs which provider logins a project's agents may
//! use across every automatic account choice, launch, cloud start/resume,
//! recovery move, cross-provider move, helper start, and project move.
//!
//! Fail-closed invariants:
//! - Absent record (`EffectiveAccountSetV1::Unrestricted`) means no project
//!   restriction; recovery groups and same-organization rules govern.
//! - Present record with an empty account list (`Restricted([[]])`) means NO
//!   account is allowed — never "any account".
//! - Each entry stores both our account ID (`"default"` or registered
//!   `reference_id`) and the provider account + organization identity
//!   (`ProviderLoginObservationV1::group_identity`) when known. For providers
//!   that report account identity (Claude, Codex), a login whose provider
//!   account cannot be told counts as outside.
//! - For an agent with a restricted set, only the set counts: it replaces
//!   recovery groups and same-organization rules, and every registered account
//!   matching the set counts as on the recovery list for that project.
//!   Cross-provider moves still require the person's switch for that provider.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::{
    AgentExecutionProfileV1, CrossProviderMoveSideV1, PROVIDER_DEFAULT_ACCOUNT_ID_V1, ProjectIdV1,
    ProviderAccountNameV1, ProviderCredentialProfileV1, ProviderIdV1,
    ProviderRecoveryAccountIdentitiesV1, ProviderRecoveryAccountV1, ProviderRecoveryPolicyV1,
    RecoveryMoveBoundaryV1, cross_provider_move_boundary, organizations_share,
    resolve_account_name,
};

pub const PROJECT_ACCOUNTS_SCHEMA_VERSION_V1: u16 = 1;
/// Read-only operations (`project_accounts.get`, `project_accounts.list`) and
/// backend enforcement of per-project account sets.
pub const PROJECT_ACCOUNTS_CAPABILITY_V1: &str = "project_accounts.v1";
/// Signed remote write operations (`project_accounts.set`,
/// `project_accounts.clear`) for SSH servers, requiring the desktop app's key.
pub const PROJECT_ACCOUNTS_SIGNED_CAPABILITY_V1: &str = "project_accounts.signed.v1";
/// Manual move override proof (`projectAccountsOverride`) allowing a person's
/// confirmed manual move outside a project's account set (local one-time
/// main-window permit or remote signed app proof).
pub const PROJECT_ACCOUNTS_MANUAL_MOVE_CAPABILITY_V1: &str = "project_accounts.manual_move.v1";

/// Retryable refusal when a project's private account-set record exists on
/// disk but cannot be read or validated. Nothing is stopped, and other
/// projects are unaffected.
pub const PROJECT_ACCOUNTS_UNREADABLE_CODE_V1: &str = "project_accounts_unreadable";
/// Terminal refusal when a start, switch, or resume would run an agent on an
/// account outside its effective project account set.
pub const PROJECT_ACCOUNTS_NOT_ALLOWED_CODE_V1: &str = "project_accounts_not_allowed";
/// Terminal refusal when an agent or CLI tries to move an agent to a project
/// whose allowed account set is not a subset of the old project's set.
pub const PROJECT_ACCOUNTS_MOVE_WIDENS_CODE_V1: &str = "project_accounts_move_widens";

/// Maximum allowed accounts stored in a single project's record.
pub const MAX_PROJECT_ALLOWED_ACCOUNTS_V1: usize = 256;
const MAX_ACCOUNT_ID_BYTES: usize = 160;
const MAX_PROVIDER_IDENTITY_BYTES: usize = 256;

/// One account allowed for a project's agents.
#[derive(Clone, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectAllowedAccountV1 {
    pub provider_id: ProviderIdV1,
    /// Registered account `reference_id`, or `"default"`
    /// (`PROVIDER_DEFAULT_ACCOUNT_ID_V1`) for the provider's own login.
    pub account_id: String,
    /// Observed provider account + organization identity
    /// (`ProviderLoginObservationV1::group_identity`: Claude
    /// `accountUuid\0organizationUuid`, Codex `account_id\0chatgpt_user_id`),
    /// when known when saved. Stored alongside `account_id` so forgetting,
    /// re-registering, or using `default` signed in to the same provider
    /// account still matches, while re-signing a slot into another account
    /// does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_identity: Option<String>,
}

impl ProjectAllowedAccountV1 {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.account_id.is_empty()
            || self.account_id.len() > MAX_ACCOUNT_ID_BYTES
            || !valid_account_id(&self.account_id)
        {
            return Err("invalid_account_id");
        }
        if let Some(identity) = &self.provider_identity
            && (identity.is_empty()
                || identity.len() > MAX_PROVIDER_IDENTITY_BYTES
                || identity.trim().is_empty()
                || identity.chars().any(|ch| ch.is_control() && ch != '\0'))
        {
            return Err("invalid_provider_identity");
        }
        Ok(())
    }
}

fn valid_account_id(value: &str) -> bool {
    if value == PROVIDER_DEFAULT_ACCOUNT_ID_V1 {
        return true;
    }
    value
        .bytes()
        .next()
        .is_some_and(|byte| byte.is_ascii_alphanumeric())
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
}

/// Private per-project record stored in Dure home under
/// `project-accounts/<sha256(project_id)>.json`.
///
/// The absence of the file means unrestricted. A present file with an empty
/// `accounts` list means NO account is allowed (never "any account").
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectAllowedAccountsRecordV1 {
    pub schema_version: u16,
    pub project_id: ProjectIdV1,
    pub accounts: Vec<ProjectAllowedAccountV1>,
    pub updated_at_ms: i64,
}

impl ProjectAllowedAccountsRecordV1 {
    pub fn validate(&self) -> Result<(), &'static str> {
        if self.schema_version != PROJECT_ACCOUNTS_SCHEMA_VERSION_V1 {
            return Err("unsupported_schema_version");
        }
        if self.accounts.len() > MAX_PROJECT_ALLOWED_ACCOUNTS_V1 {
            return Err("too_many_accounts");
        }
        if self.updated_at_ms < 0 {
            return Err("invalid_timestamp");
        }
        for account in &self.accounts {
            account.validate()?;
        }
        Ok(())
    }

    /// Deduplicates identical entries while preserving deterministic order.
    pub fn normalize(&mut self) {
        let mut seen = BTreeSet::new();
        self.accounts.retain(|entry| seen.insert(entry.clone()));
    }
}

/// Providers whose login observation reports a durable provider account +
/// organization identity (`ProviderLoginObservationV1::group_identity`).
/// On these providers, a login whose provider account cannot be told always
/// counts as outside any restricted project account set.
#[must_use]
pub fn provider_reports_account_identity(provider_id: &ProviderIdV1) -> bool {
    matches!(provider_id.as_str(), "claude" | "codex")
}

pub const ACCOUNT_KEEPS_CAPABILITY_V1: &str = "account_keeps.v1";
pub const ACCOUNT_KEEPS_SIGNED_CAPABILITY_V1: &str = "account_keeps.signed.v1";

/// The slot is durable even while its login or a named project is absent.
/// An empty list is a request to remove the file and is invalid on disk.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AccountKeepRecordV1 {
    pub schema_version: u16,
    pub account: ProjectAllowedAccountV1,
    pub project_ids: Vec<ProjectIdV1>,
    pub updated_at_ms: i64,
}

impl AccountKeepRecordV1 {
    pub fn validate(&self) -> Result<(), &'static str> {
        self.account.validate()?;
        if self.schema_version != PROJECT_ACCOUNTS_SCHEMA_VERSION_V1
            || self.updated_at_ms < 0
            || self.project_ids.len() > 256
            || self.project_ids.iter().collect::<BTreeSet<_>>().len() != self.project_ids.len()
        {
            return Err("invalid_account_keep");
        }
        Ok(())
    }
}

/// The filename is also the only remaining authority when a record is damaged.
#[must_use]
pub fn account_keep_filename(provider: &ProviderIdV1, id: &str) -> String {
    let hash = Sha256::digest(format!("{}\0{id}", provider.as_str()));
    format!("{hash:x}.json")
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum KeepRefusal<'a> {
    KeptFor(&'a [ProjectIdV1]),
    Unreadable,
}

/// Effective account boundary for a project, agent, or start.
///
/// - `Unrestricted`: no project account set applies (recovery groups and
///   same-organization rules govern instead).
/// - `Restricted(sets)`: every constituent list in `sets` must allow the
///   login (intersection). A single restricted project has one list; a
///   cross-project helper intersects its parent's effective set with the
///   target project's set. Any empty list allows NO login.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum EffectiveAccountSetV1 {
    #[default]
    Unrestricted,
    Restricted(Vec<Vec<ProjectAllowedAccountV1>>),
    /// Only the working project's exclusions. Inherited sets never carry a parent's keeps.
    WithKeeps {
        sets: Vec<Vec<ProjectAllowedAccountV1>>,
        excluded: Vec<AccountKeepRecordV1>,
        unreadable: Vec<String>,
    },
}

impl EffectiveAccountSetV1 {
    #[must_use]
    pub fn from_record(record: Option<ProjectAllowedAccountsRecordV1>) -> Self {
        match record {
            None => Self::Unrestricted,
            Some(record) => Self::Restricted(vec![record.accounts]),
        }
    }

    #[must_use]
    pub fn restricted(accounts: Vec<ProjectAllowedAccountV1>) -> Self {
        Self::Restricted(vec![accounts])
    }

    #[must_use]
    pub fn is_restricted(&self) -> bool {
        self.restrictions().is_some()
    }

    #[must_use]
    pub fn needs_check(&self) -> bool {
        !matches!(self, Self::Unrestricted)
    }

    #[must_use]
    pub fn has_empty_restriction(&self) -> bool {
        self.restrictions()
            .is_some_and(|sets| sets.iter().any(Vec::is_empty))
    }

    /// Inherit only the parent's sets. The right hand side owns the work.
    #[must_use]
    pub fn intersect(&self, mut target: Self) -> Self {
        let Some(parent) = self.restrictions() else {
            return target;
        };
        if matches!(target, Self::Unrestricted) {
            return Self::Restricted(parent.to_vec());
        }
        let (Self::Restricted(sets) | Self::WithKeeps { sets, .. }) = &mut target else {
            unreachable!()
        };
        for entries in parent {
            if !sets.contains(entries) {
                sets.push(entries.clone());
            }
        }
        target
    }

    #[must_use]
    pub fn restrictions(&self) -> Option<&[Vec<ProjectAllowedAccountV1>]> {
        match self {
            Self::Unrestricted => None,
            Self::WithKeeps { sets, .. } if sets.is_empty() => None,
            Self::Restricted(sets) | Self::WithKeeps { sets, .. } => Some(sets),
        }
    }

    #[must_use]
    pub fn with_keeps(
        self,
        project: Option<&ProjectIdV1>,
        mut excluded: Vec<AccountKeepRecordV1>,
        unreadable: Vec<String>,
    ) -> Self {
        excluded.retain(|record| project.is_none_or(|p| !record.project_ids.contains(p)));
        if excluded.is_empty() && unreadable.is_empty() {
            return self;
        }
        Self::WithKeeps {
            sets: self.restrictions().unwrap_or_default().to_vec(),
            excluded,
            unreadable,
        }
    }

    /// The project's own set alone, for an Agent that stays on its account.
    #[must_use]
    pub fn without_keeps(self) -> Self {
        match self {
            Self::WithKeeps { sets, .. } if sets.is_empty() => Self::Unrestricted,
            Self::WithKeeps { sets, .. } => Self::Restricted(sets),
            other => other,
        }
    }

    /// A keep denies by slot OR identity. A slot can change logins, and the
    /// original login can reappear in a different slot. Never match two unknowns.
    #[must_use]
    pub fn keep_refusal(
        &self,
        provider: &ProviderIdV1,
        login: &AgentExecutionProfileV1,
        registered: &[ProviderCredentialProfileV1],
        identities: &ProviderRecoveryAccountIdentitiesV1,
    ) -> Option<KeepRefusal<'_>> {
        let Self::WithKeeps {
            excluded,
            unreadable,
            ..
        } = self
        else {
            return None;
        };
        let observed = identities.account_for_login(login, registered);
        let login_id = login
            .reference_id()
            .unwrap_or(PROVIDER_DEFAULT_ACCOUNT_ID_V1);
        let matches_slot = |id: &str| {
            id == login_id || observed.is_some_and(|v| identities.account_of(id) == Some(v))
        };
        if !unreadable.is_empty() {
            let damaged = |id: &str| unreadable.contains(&account_keep_filename(provider, id));
            if damaged(login_id)
                || std::iter::once(PROVIDER_DEFAULT_ACCOUNT_ID_V1)
                    .chain(registered.iter().map(|p| p.reference_id.as_str()))
                    .any(|id| matches_slot(id) && damaged(id))
            {
                return Some(KeepRefusal::Unreadable);
            }
        }
        excluded
            .iter()
            .find(|r| {
                &r.account.provider_id == provider
                    && (matches_slot(&r.account.account_id)
                        || observed
                            .is_some_and(|v| r.account.provider_identity.as_deref() == Some(v)))
            })
            .map(|r| KeepRefusal::KeptFor(&r.project_ids))
    }

    /// Whether `login` on `provider_id` is allowed by every constituent set.
    #[must_use]
    pub fn allows_login(
        &self,
        provider_id: &ProviderIdV1,
        login: &AgentExecutionProfileV1,
        registered: &[ProviderCredentialProfileV1],
        identities: &ProviderRecoveryAccountIdentitiesV1,
    ) -> bool {
        if self
            .keep_refusal(provider_id, login, registered, identities)
            .is_some()
        {
            return false;
        }
        let Some(sets) = self.restrictions() else {
            return true;
        };
        if sets.is_empty() {
            return false;
        }
        // An unclaimed reference ID cannot prove which login it runs on.
        if login.unclaimed_reference_id().is_some() {
            return false;
        }
        let observed_identity = identities.account_for_login(login, registered);
        if provider_reports_account_identity(provider_id) && observed_identity.is_none() {
            return false;
        }
        sets.iter().all(|entries| {
            entries_allow_login(
                entries,
                provider_id,
                login,
                registered,
                identities,
                observed_identity,
            )
        })
    }

    /// Whether any login of `provider_id` (among `registered` plus `"default"`
    /// when `include_default` is true) is allowed by this set.
    #[must_use]
    pub fn has_any_allowed_login_for_provider(
        &self,
        provider_id: &ProviderIdV1,
        registered: &[ProviderCredentialProfileV1],
        identities: &ProviderRecoveryAccountIdentitiesV1,
        include_default: bool,
    ) -> bool {
        if include_default
            && self.allows_login(
                provider_id,
                &AgentExecutionProfileV1::ProviderDefault,
                registered,
                identities,
            )
        {
            return true;
        }
        registered.iter().any(|profile| {
            self.allows_login(
                provider_id,
                &profile.execution_profile(),
                registered,
                identities,
            )
        })
    }
}

fn entry_matches_login_id(
    account_id: &str,
    login: &AgentExecutionProfileV1,
    registered: &[ProviderCredentialProfileV1],
) -> bool {
    match login {
        AgentExecutionProfileV1::ProviderDefault => account_id == PROVIDER_DEFAULT_ACCOUNT_ID_V1,
        AgentExecutionProfileV1::CredentialReference { reference_id, .. } => {
            account_id == reference_id
                || registered
                    .iter()
                    .any(|profile| profile.reference_id == account_id && profile.is_login(login))
        }
    }
}

fn entries_allow_login(
    entries: &[ProjectAllowedAccountV1],
    provider_id: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
    registered: &[ProviderCredentialProfileV1],
    identities: &ProviderRecoveryAccountIdentitiesV1,
    observed_identity: Option<&str>,
) -> bool {
    entries.iter().any(|entry| {
        if entry.provider_id != *provider_id {
            return false;
        }
        if let (Some(stored), Some(observed)) =
            (entry.provider_identity.as_deref(), observed_identity)
        {
            return stored == observed;
        }
        if entry.provider_identity.is_some() {
            // The entry names a specific provider identity, and this login's
            // provider identity could not be read.
            return false;
        }
        if entry_matches_login_id(&entry.account_id, login, registered) {
            return true;
        }
        if let Some(observed) = observed_identity {
            return identities.account_of(&entry.account_id) == Some(observed);
        }
        false
    })
}

/// Decision for starting, switching, or resuming an agent on one account.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectAccountDecisionV1 {
    Allowed,
    OutsideProjectSet,
}

impl ProjectAccountDecisionV1 {
    #[must_use]
    pub fn is_allowed(self) -> bool {
        self == Self::Allowed
    }
}

/// Single decision function for whether an agent/start may use `login` on
/// `provider_id` under `set`.
#[must_use]
pub fn decide_account_start(
    set: &EffectiveAccountSetV1,
    provider_id: &ProviderIdV1,
    login: &AgentExecutionProfileV1,
    registered: &[ProviderCredentialProfileV1],
    identities: &ProviderRecoveryAccountIdentitiesV1,
) -> ProjectAccountDecisionV1 {
    if set.allows_login(provider_id, login, registered, identities) {
        ProjectAccountDecisionV1::Allowed
    } else {
        ProjectAccountDecisionV1::OutsideProjectSet
    }
}

/// Boundary decision for moving an existing agent from `source` to `target`
/// (same-provider or cross-provider).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum AccountMoveBoundaryV1 {
    Allowed,
    OutsideProjectSet,
    OutsideGroup,
    OtherOrganization,
}

impl AccountMoveBoundaryV1 {
    #[must_use]
    pub fn is_allowed(self) -> bool {
        self == Self::Allowed
    }
}

/// Inputs to [`decide_account_move`].
#[derive(Clone, Copy, Debug)]
pub struct AccountMoveBoundaryRequestV1<'a> {
    pub set: &'a EffectiveAccountSetV1,
    pub source_provider: &'a ProviderIdV1,
    pub source: CrossProviderMoveSideV1<'a>,
    pub target_provider: &'a ProviderIdV1,
    pub target: CrossProviderMoveSideV1<'a>,
}

/// Single decision function for moving an agent between accounts (same or
/// different provider).
///
/// Precedence:
/// - When `set` is `Restricted(_)`, ONLY `set` governs (replacing recovery
///   groups and same-organization rules). The move is allowed iff `set`
///   allows `target`.
/// - When `set` is `Unrestricted`, existing recovery group and
///   same-organization boundaries apply unchanged.
#[must_use]
pub fn decide_account_move(request: AccountMoveBoundaryRequestV1<'_>) -> AccountMoveBoundaryV1 {
    if request.set.is_restricted() {
        return if request.set.allows_login(
            request.target_provider,
            request.target.login.login,
            request.target.registered,
            request.target.identities,
        ) {
            AccountMoveBoundaryV1::Allowed
        } else {
            AccountMoveBoundaryV1::OutsideProjectSet
        };
    }
    let boundary = if request.source_provider == request.target_provider {
        match request.source.policy {
            Some(policy) => policy.move_boundary_with(
                request.source.registered,
                request.source.identities,
                request.source.login,
                request.target.login,
            ),
            None if organizations_share(
                request.source.login.organization,
                request.target.login.organization,
            ) =>
            {
                RecoveryMoveBoundaryV1::Allowed
            }
            None => RecoveryMoveBoundaryV1::OtherOrganization,
        }
    } else {
        cross_provider_move_boundary(request.source, request.target)
    };
    match boundary {
        RecoveryMoveBoundaryV1::Allowed
            if request
                .set
                .keep_refusal(
                    request.target_provider,
                    request.target.login.login,
                    request.target.registered,
                    request.target.identities,
                )
                .is_some() =>
        {
            AccountMoveBoundaryV1::OutsideProjectSet
        }
        RecoveryMoveBoundaryV1::Allowed => AccountMoveBoundaryV1::Allowed,
        RecoveryMoveBoundaryV1::OutsideGroup => AccountMoveBoundaryV1::OutsideGroup,
        RecoveryMoveBoundaryV1::OtherOrganization => AccountMoveBoundaryV1::OtherOrganization,
    }
}

/// Per-provider inputs for building an effective recovery policy under a
/// project account set.
#[derive(Clone, Debug)]
pub struct GoOnProviderInputsV1<'a> {
    pub provider_id: &'a ProviderIdV1,
    pub registered: &'a [ProviderCredentialProfileV1],
    pub names: &'a [ProviderAccountNameV1],
    pub identities: &'a ProviderRecoveryAccountIdentitiesV1,
}

/// Builds the effective recovery policy for a project's agent on `provider_id`.
///
/// - When `set` is `Unrestricted`, returns `global_policy` unchanged.
/// - When `set` is `Restricted(_)`:
///   - Keeps `enabled`, `continue_after_reset`, `activated_at_ms`, `revision`,
///     and `updated_at_ms` from `global_policy`.
///   - Every registered account matching `set` counts as on the recovery list
///     for this project (preserving global policy order first, deduplicated by
///     `credential_generation`).
fn filter_go_on_with(
    set: &EffectiveAccountSetV1,
    own_provider: &ProviderIdV1,
    list: &[ProviderRecoveryAccountV1],
    go_on_providers: &[GoOnProviderInputsV1<'_>],
) -> Vec<ProviderRecoveryAccountV1> {
    let enabled_other_providers: BTreeSet<&ProviderIdV1> = list
        .iter()
        .map(|account| &account.profile.provider_id)
        .filter(|provider| *provider != own_provider)
        .collect();
    let mut filtered = Vec::new();
    for other in go_on_providers {
        if !enabled_other_providers.contains(other.provider_id) {
            continue;
        }
        let global_for_other: Vec<ProviderRecoveryAccountV1> = list
            .iter()
            .filter(|account| &account.profile.provider_id == other.provider_id)
            .cloned()
            .collect();
        filtered.extend(allowed_recovery_accounts(
            set,
            other.provider_id,
            &global_for_other,
            other.registered,
            other.names,
            other.identities,
        ));
    }
    filtered
}

/// Computes the effective [`ProviderRecoveryPolicyV1`] for an agent under `set`.
///
/// - When `set` is [`EffectiveAccountSetV1::Unrestricted`], returns
///   `global_policy` unchanged.
/// - When `set` is restricted:
///   - Replaces `accounts` with every registered account of
///     `global_policy.provider_id` that matches `set`, preserving order and
///     names from `global_policy.accounts` first (so unlisted accounts in `set`
///     count as on the recovery list for this project).
///   - Clears `groups` because `set` replaces recovery groups and
///     same-organization boundaries.
///   - Keeps cross-provider `go_on_with` and `terminals_go_on_with` ONLY for
///     providers the person enabled in each respective global list, populated
///     with every registered account of those providers that matches `set`.
#[must_use]
pub fn effective_recovery_policy(
    set: &EffectiveAccountSetV1,
    global_policy: &ProviderRecoveryPolicyV1,
    registered: &[ProviderCredentialProfileV1],
    names: &[ProviderAccountNameV1],
    identities: &ProviderRecoveryAccountIdentitiesV1,
    go_on_providers: &[GoOnProviderInputsV1<'_>],
) -> ProviderRecoveryPolicyV1 {
    if !set.is_restricted() {
        let mut policy = global_policy.clone();
        if set.needs_check() {
            // Retain the original generations, order and both providers' boundaries.
            policy.accounts.retain(|a| {
                set.allows_login(
                    &policy.provider_id,
                    &a.execution_profile(),
                    registered,
                    identities,
                )
            });
            for list in [&mut policy.go_on_with, &mut policy.terminals_go_on_with] {
                list.retain(|a| {
                    go_on_providers.iter().any(|other| {
                        *other.provider_id == a.profile.provider_id
                            && set.allows_login(
                                other.provider_id,
                                &a.execution_profile(),
                                other.registered,
                                other.identities,
                            )
                    })
                });
            }
        }
        return policy;
    }
    let accounts = allowed_recovery_accounts(
        set,
        &global_policy.provider_id,
        &global_policy.accounts,
        registered,
        names,
        identities,
    );
    let go_on_with = filter_go_on_with(
        set,
        &global_policy.provider_id,
        &global_policy.go_on_with,
        go_on_providers,
    );
    let terminals_go_on_with = filter_go_on_with(
        set,
        &global_policy.provider_id,
        &global_policy.terminals_go_on_with,
        go_on_providers,
    );
    ProviderRecoveryPolicyV1 {
        schema_version: global_policy.schema_version,
        provider_id: global_policy.provider_id.clone(),
        revision: global_policy.revision,
        enabled: global_policy.enabled,
        accounts,
        continue_after_reset: global_policy.continue_after_reset,
        groups: Vec::new(),
        go_on_with,
        terminals_go_on_with,
        terminals_go_on_since_ms: global_policy.terminals_go_on_since_ms,
        activated_at_ms: global_policy.activated_at_ms,
        updated_at_ms: global_policy.updated_at_ms,
    }
}

/// Ordered, generation-deduplicated registered accounts of `provider_id`
/// allowed by `set`, preferring any order/names already in `preferred`.
#[must_use]
pub fn allowed_recovery_accounts(
    set: &EffectiveAccountSetV1,
    provider_id: &ProviderIdV1,
    preferred: &[ProviderRecoveryAccountV1],
    registered: &[ProviderCredentialProfileV1],
    names: &[ProviderAccountNameV1],
    identities: &ProviderRecoveryAccountIdentitiesV1,
) -> Vec<ProviderRecoveryAccountV1> {
    let mut result = Vec::new();
    if !set.is_restricted() {
        return preferred
            .iter()
            .filter(|a| {
                a.profile.provider_id == *provider_id
                    && set.allows_login(provider_id, &a.execution_profile(), registered, identities)
            })
            .cloned()
            .collect();
    }
    let mut seen_generations = BTreeSet::new();
    for account in preferred {
        if account.profile.provider_id != *provider_id {
            continue;
        }
        let Some(current) = registered
            .iter()
            .find(|profile| profile.reference_id == account.profile.reference_id)
        else {
            continue;
        };
        if !seen_generations.contains(&current.credential_generation)
            && set.allows_login(
                provider_id,
                &current.execution_profile(),
                registered,
                identities,
            )
        {
            seen_generations.insert(current.credential_generation.clone());
            let name = resolve_account_name(names, None, &current.execution_profile())
                .unwrap_or_else(|| account.name.clone());
            result.push(ProviderRecoveryAccountV1 {
                profile: current.clone(),
                name,
            });
        }
    }
    for profile in registered {
        if profile.provider_id != *provider_id
            || seen_generations.contains(&profile.credential_generation)
        {
            continue;
        }
        if set.allows_login(
            provider_id,
            &profile.execution_profile(),
            registered,
            identities,
        ) {
            seen_generations.insert(profile.credential_generation.clone());
            let name = resolve_account_name(names, None, &profile.execution_profile())
                .unwrap_or_else(|| profile.reference_id.clone());
            result.push(ProviderRecoveryAccountV1 {
                profile: profile.clone(),
                name,
            });
        }
    }
    result
}

/// Outcome of checking whether an agent or CLI may move an agent to another
/// project without a person confirming in the app.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ProjectMoveCheckV1 {
    Allowed,
    /// The target project allows accounts that the source project's effective
    /// set does not allow (including moving from a restricted project to an
    /// unrestricted project).
    WidensAccountSet,
    /// The agent's current login is not allowed by the target project's set.
    CurrentAccountNotAllowed,
}

/// Checks whether an agent or CLI may move an agent from `old_set` to
/// `new_set` while keeping `(current_provider, current_login)`.
///
/// Allowed iff:
/// 1. `new_set` allows `(current_provider, current_login)` (checked first so a
///    move to a project that does not allow the current account always reports
///    `CurrentAccountNotAllowed`, even when `new_set` is also not a subset of
///    `old_set`), AND
/// 2. `new_set ⊆ old_set` (the new project has no account the old project lacks).
#[must_use]
pub fn project_move_allowed_without_person(
    old_set: &EffectiveAccountSetV1,
    new_set: &EffectiveAccountSetV1,
    current_provider: &ProviderIdV1,
    current_login: &AgentExecutionProfileV1,
    registered_by_provider: &BTreeMap<ProviderIdV1, Vec<ProviderCredentialProfileV1>>,
    identities_by_provider: &BTreeMap<ProviderIdV1, ProviderRecoveryAccountIdentitiesV1>,
) -> ProjectMoveCheckV1 {
    let registered = registered_by_provider
        .get(current_provider)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let empty = ProviderRecoveryAccountIdentitiesV1::default();
    let identities = identities_by_provider
        .get(current_provider)
        .unwrap_or(&empty);
    if !new_set.allows_login(current_provider, current_login, registered, identities) {
        return ProjectMoveCheckV1::CurrentAccountNotAllowed;
    }
    if !is_subset_of(
        new_set,
        old_set,
        registered_by_provider,
        identities_by_provider,
    ) {
        return ProjectMoveCheckV1::WidensAccountSet;
    }
    ProjectMoveCheckV1::Allowed
}

/// Fail-closed subset check: returns `true` only when every account allowed by
/// `candidate` is guaranteed to be allowed by `superset`.
fn is_subset_of(
    candidate: &EffectiveAccountSetV1,
    superset: &EffectiveAccountSetV1,
    registered_by_provider: &BTreeMap<ProviderIdV1, Vec<ProviderCredentialProfileV1>>,
    identities_by_provider: &BTreeMap<ProviderIdV1, ProviderRecoveryAccountIdentitiesV1>,
) -> bool {
    match (candidate.restrictions(), superset.restrictions()) {
        (_, None) => true,
        (None, Some(_)) => false,
        (Some(cand_sets), Some(sup_sets)) => {
            if cand_sets.iter().any(Vec::is_empty) {
                return true;
            }
            // Every account that satisfies ALL constituent lists of `candidate`
            // must satisfy ALL constituent lists of `superset`. Since a single
            // target project has one constituent list, verify every entry in
            // every candidate list (or at least one candidate list whose
            // entries are all covered by every superset list).
            cand_sets.iter().any(|cand_entries| {
                cand_entries.iter().all(|entry| {
                    sup_sets.iter().all(|sup_entries| {
                        entry_covered_by(
                            entry,
                            sup_entries,
                            registered_by_provider,
                            identities_by_provider,
                        )
                    })
                })
            })
        }
    }
}

fn entry_covered_by(
    entry: &ProjectAllowedAccountV1,
    superset: &[ProjectAllowedAccountV1],
    registered_by_provider: &BTreeMap<ProviderIdV1, Vec<ProviderCredentialProfileV1>>,
    identities_by_provider: &BTreeMap<ProviderIdV1, ProviderRecoveryAccountIdentitiesV1>,
) -> bool {
    let registered = registered_by_provider
        .get(&entry.provider_id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
    let empty = ProviderRecoveryAccountIdentitiesV1::default();
    let identities = identities_by_provider
        .get(&entry.provider_id)
        .unwrap_or(&empty);
    superset.iter().any(|sup| {
        if sup.provider_id != entry.provider_id {
            return false;
        }
        match (&entry.provider_identity, &sup.provider_identity) {
            (Some(entry_id), Some(sup_id)) => entry_id == sup_id,
            (Some(entry_id), None) => {
                // `sup` matches by account ID (or any login sharing that
                // slot's observed identity). It covers `entry_id` only if we
                // can verify `sup.account_id` currently has `entry_id` (or
                // same ID when provider doesn't report identity).
                if provider_reports_account_identity(&entry.provider_id) {
                    identities.account_of(&sup.account_id) == Some(entry_id.as_str())
                } else {
                    same_account_slot(&entry.account_id, &sup.account_id, registered)
                }
            }
            (None, Some(_)) => {
                // `entry` does not pin a provider identity while `sup` does:
                // if `entry.account_id` were ever re-signed into another
                // provider account, `entry` would allow it while `sup` would
                // not. Fail closed.
                false
            }
            (None, None) => same_account_slot(&entry.account_id, &sup.account_id, registered),
        }
    })
}

fn same_account_slot(left: &str, right: &str, registered: &[ProviderCredentialProfileV1]) -> bool {
    if left == right {
        return true;
    }
    let gen_of = |id: &str| {
        registered
            .iter()
            .find(|profile| profile.reference_id == id)
            .map(|profile| profile.credential_generation.as_str())
    };
    matches!((gen_of(left), gen_of(right)), (Some(a), Some(b)) if a == b)
}

/// Canonical refusal copy shared across backend operations and boundaries.
#[must_use]
pub fn project_accounts_not_allowed_message(
    set: &EffectiveAccountSetV1,
    cross_project_helper: bool,
) -> &'static str {
    if cross_project_helper {
        "No shared account is allowed by both the parent agent's project and the \
         target project (or the chosen account is outside their shared set). Only the \
         person in the Dure app can change a project's allowed accounts. Nothing was \
         started."
    } else if set.has_empty_restriction() {
        "This project's allowed account set is empty, so no account can run agents \
         for it. Only the person in the Dure app can change a project's allowed \
         accounts. Nothing was started or changed."
    } else {
        "That account is not in this project's allowed account set (or its provider \
         account could not be identified). Only the person in the Dure app can widen \
         a project's allowed accounts. Nothing was started or changed."
    }
}

#[must_use]
pub fn project_accounts_unreadable_message(
    project_id: &ProjectIdV1,
    error: &impl std::fmt::Display,
) -> String {
    format!(
        "Could not read the allowed account set for project \"{}\": {error}. Nothing was \
         stopped or changed; automatic account choices for this project are held until the \
         record can be read.",
        project_id.as_str()
    )
}

#[must_use]
pub fn project_accounts_move_widens_message(source: &ProjectIdV1, target: &ProjectIdV1) -> String {
    format!(
        "Project \"{}\" allows accounts that project \"{}\" does not allow. Only the person \
         in the Dure app can move an agent to a wider account set. Nothing was stopped or moved.",
        target.as_str(),
        source.as_str()
    )
}

#[must_use]
pub fn project_accounts_move_current_not_allowed_message(target: &ProjectIdV1) -> String {
    format!(
        "This agent's current account is not allowed for project \"{}\". Only the person in \
         the Dure app can change a project's allowed accounts. Nothing was stopped or moved.",
        target.as_str()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        ProviderOrganizationKindV1, ProviderOrganizationV1, ProviderRecoveryGroupV1,
        ProviderRecoveryLoginV1,
    };

    fn provider(name: &str) -> ProviderIdV1 {
        ProviderIdV1::new(name).unwrap()
    }

    fn profile(prov: &str, id: &str, generation: &str) -> ProviderCredentialProfileV1 {
        ProviderCredentialProfileV1 {
            schema_version: 1,
            provider_id: provider(prov),
            reference_id: id.to_owned(),
            credential_generation: generation.to_owned(),
        }
    }

    fn entry(prov: &str, id: &str, identity: Option<&str>) -> ProjectAllowedAccountV1 {
        ProjectAllowedAccountV1 {
            provider_id: provider(prov),
            account_id: id.to_owned(),
            provider_identity: identity.map(str::to_owned),
        }
    }

    fn org(id: &str, kind: ProviderOrganizationKindV1) -> ProviderOrganizationV1 {
        ProviderOrganizationV1 {
            id: id.to_owned(),
            name: Some(id.to_owned()),
            plan: None,
            kind: Some(kind),
        }
    }

    #[test]
    fn empty_record_forbids_every_account_while_absent_record_is_unrestricted() {
        let claude = provider("claude");
        let work = profile("claude", "work-1", "gen-1");
        let registered = [work.clone()];
        let mut identities = ProviderRecoveryAccountIdentitiesV1::default();
        identities.insert_profile("work-1", "gen-1", "acct-1\0org-1");

        let unrestricted = EffectiveAccountSetV1::from_record(None);
        assert!(
            decide_account_start(
                &unrestricted,
                &claude,
                &work.execution_profile(),
                &registered,
                &identities
            )
            .is_allowed()
        );

        let empty_record = ProjectAllowedAccountsRecordV1 {
            schema_version: 1,
            project_id: ProjectIdV1::new("proj-a").unwrap(),
            accounts: Vec::new(),
            updated_at_ms: 100,
        };
        assert!(empty_record.validate().is_ok());
        let empty = EffectiveAccountSetV1::from_record(Some(empty_record));
        assert!(empty.has_empty_restriction());
        assert_eq!(
            decide_account_start(
                &empty,
                &claude,
                &work.execution_profile(),
                &registered,
                &identities
            ),
            ProjectAccountDecisionV1::OutsideProjectSet
        );
        assert_eq!(
            decide_account_start(
                &empty,
                &claude,
                &AgentExecutionProfileV1::ProviderDefault,
                &registered,
                &identities
            ),
            ProjectAccountDecisionV1::OutsideProjectSet
        );
    }

    #[test]
    fn matches_by_provider_identity_or_account_id_and_unknown_claude_codex_is_outside() {
        let claude = provider("claude");
        let work_new = profile("claude", "work-readded", "gen-new");
        let personal = profile("claude", "personal", "gen-p");
        let unknown = profile("claude", "work-1", "gen-unk");
        let registered = [work_new.clone(), personal.clone(), unknown.clone()];

        let mut identities = ProviderRecoveryAccountIdentitiesV1::default();
        identities.insert_profile("work-readded", "gen-new", "acct-1\0org-co");
        identities.insert_profile("personal", "gen-p", "acct-2\0org-personal");
        identities.insert(PROVIDER_DEFAULT_ACCOUNT_ID_V1, "acct-1\0org-co");
        // Note: `work-1` has NO observed identity (signed out / unreadable).

        let set = EffectiveAccountSetV1::restricted(vec![entry(
            "claude",
            "work-1",
            Some("acct-1\0org-co"),
        )]);

        // Re-registered under a different ID with same provider identity -> allowed!
        assert!(
            decide_account_start(
                &set,
                &claude,
                &work_new.execution_profile(),
                &registered,
                &identities
            )
            .is_allowed()
        );
        // Provider default signed in to the same provider identity -> allowed!
        assert!(
            decide_account_start(
                &set,
                &claude,
                &AgentExecutionProfileV1::ProviderDefault,
                &registered,
                &identities
            )
            .is_allowed()
        );
        // Personal account -> outside!
        assert_eq!(
            decide_account_start(
                &set,
                &claude,
                &personal.execution_profile(),
                &registered,
                &identities
            ),
            ProjectAccountDecisionV1::OutsideProjectSet
        );
        // Login whose provider identity cannot be told -> OUTSIDE even if account_id matches!
        assert_eq!(
            decide_account_start(
                &set,
                &claude,
                &unknown.execution_profile(),
                &registered,
                &identities
            ),
            ProjectAccountDecisionV1::OutsideProjectSet
        );
        // If `work-1` is re-signed into a DIFFERENT provider account -> OUTSIDE!
        identities.insert_profile("work-1", "gen-unk", "acct-2\0org-personal");
        assert_eq!(
            decide_account_start(
                &set,
                &claude,
                &unknown.execution_profile(),
                &registered,
                &identities
            ),
            ProjectAccountDecisionV1::OutsideProjectSet
        );
        // Unclaimed reference ID -> OUTSIDE!
        let unclaimed = AgentExecutionProfileV1::CredentialReference {
            reference_id: "work-readded".to_owned(),
            credential_generation: None,
        };
        assert_eq!(
            decide_account_start(&set, &claude, &unclaimed, &registered, &identities),
            ProjectAccountDecisionV1::OutsideProjectSet
        );
    }

    #[test]
    fn antigravity_without_provider_identity_matches_claimed_account_id() {
        let agy = provider("antigravity");
        let seat_a = profile("antigravity", "agy-a", "gen-a");
        let seat_b = profile("antigravity", "agy-b", "gen-b");
        let registered = [seat_a.clone(), seat_b.clone()];
        let identities = ProviderRecoveryAccountIdentitiesV1::default();
        let set = EffectiveAccountSetV1::restricted(vec![entry("antigravity", "agy-a", None)]);

        assert!(
            decide_account_start(
                &set,
                &agy,
                &seat_a.execution_profile(),
                &registered,
                &identities
            )
            .is_allowed()
        );
        assert_eq!(
            decide_account_start(
                &set,
                &agy,
                &seat_b.execution_profile(),
                &registered,
                &identities
            ),
            ProjectAccountDecisionV1::OutsideProjectSet
        );
    }

    #[test]
    fn restricted_set_replaces_groups_and_same_organization_and_lists_all_set_accounts() {
        let claude = provider("claude");
        let codex = provider("codex");
        let co_a = profile("claude", "co-a", "gen-a");
        let co_b = profile("claude", "co-b", "gen-b");
        let personal = profile("claude", "personal", "gen-p");
        let codex_co = profile("codex", "cx-co", "gen-cx-co");
        let codex_p = profile("codex", "cx-p", "gen-cx-p");
        let claude_reg = [co_a.clone(), co_b.clone(), personal.clone()];
        let codex_reg = [codex_co.clone(), codex_p.clone()];

        let mut claude_ids = ProviderRecoveryAccountIdentitiesV1::default();
        claude_ids.insert_profile("co-a", "gen-a", "u1\0org-a");
        claude_ids.insert_profile("co-b", "gen-b", "u2\0org-b");
        claude_ids.insert_profile("personal", "gen-p", "u3\0org-p");

        let mut codex_ids = ProviderRecoveryAccountIdentitiesV1::default();
        codex_ids.insert_profile("cx-co", "gen-cx-co", "ws-co\0u-co");
        codex_ids.insert_profile("cx-p", "gen-cx-p", "ws-p\0u-p");

        // Global policy ONLY lists `personal` and puts `co-a` in a group with `personal`,
        // while enabling Codex `go_on_with` via `cx-p`.
        let global_policy = ProviderRecoveryPolicyV1 {
            schema_version: 1,
            provider_id: claude.clone(),
            revision: 3,
            enabled: true,
            accounts: vec![ProviderRecoveryAccountV1 {
                profile: personal.clone(),
                name: "Personal".to_owned(),
            }],
            continue_after_reset: true,
            groups: vec![ProviderRecoveryGroupV1 {
                name: "Old group".to_owned(),
                accounts: vec!["co-a".to_owned(), "personal".to_owned()],
            }],
            go_on_with: vec![ProviderRecoveryAccountV1 {
                profile: codex_p.clone(),
                name: "Codex Personal".to_owned(),
            }],
            terminals_go_on_with: vec![ProviderRecoveryAccountV1 {
                profile: codex_p.clone(),
                name: "Codex Personal".to_owned(),
            }],
            terminals_go_on_since_ms: Some(1),
            activated_at_ms: Some(1),
            updated_at_ms: 2,
        };

        // Project set allows `co-a`, `co-b` (different orgs!), and `cx-co`.
        let set = EffectiveAccountSetV1::restricted(vec![
            entry("claude", "co-a", Some("u1\0org-a")),
            entry("claude", "co-b", Some("u2\0org-b")),
            entry("codex", "cx-co", Some("ws-co\0u-co")),
        ]);

        let org_a = org("org-a", ProviderOrganizationKindV1::Company);
        let org_b = org("org-b", ProviderOrganizationKindV1::Company);
        let org_p = org("org-p", ProviderOrganizationKindV1::Personal);

        let keep = |account| AccountKeepRecordV1 {
            schema_version: 1,
            account,
            project_ids: vec![ProjectIdV1::new("notes").unwrap()],
            updated_at_ms: 1,
        };
        let mut keeps = vec![
            keep(entry("codex", "cx-p", None)),
            keep(entry("claude", "personal", None)),
        ];
        let narrowed = EffectiveAccountSetV1::default().with_keeps(None, keeps.clone(), vec![]);
        let inputs = [GoOnProviderInputsV1 {
            provider_id: &codex,
            registered: &codex_reg,
            identities: &codex_ids,
            names: &[],
        }];
        let filtered = effective_recovery_policy(
            &narrowed,
            &global_policy,
            &claude_reg,
            &[],
            &claude_ids,
            &inputs,
        );
        assert_eq!(filtered.groups, global_policy.groups);
        assert!(filtered.accounts.is_empty());
        assert!(filtered.go_on_with.is_empty());
        assert!(filtered.terminals_go_on_with.is_empty());
        assert!(filtered.continue_after_reset);
        keeps.push(keep(entry("claude", "co-b", None)));
        let limited = set.clone().with_keeps(None, keeps, vec![]);
        let effective = effective_recovery_policy(
            &limited,
            &global_policy,
            &claude_reg,
            &[],
            &claude_ids,
            &inputs,
        );
        assert_eq!(effective.accounts.len(), 1);
        assert_eq!(effective.accounts[0].profile, co_a);
        let check = |policy| {
            decide_account_move(AccountMoveBoundaryRequestV1 {
                set: &narrowed,
                source_provider: &claude,
                target_provider: &claude,
                source: CrossProviderMoveSideV1 {
                    policy,
                    registered: &claude_reg,
                    identities: &claude_ids,
                    login: ProviderRecoveryLoginV1 {
                        login: &co_a.execution_profile(),
                        organization: Some(&org_a),
                    },
                },
                target: CrossProviderMoveSideV1 {
                    policy,
                    registered: &claude_reg,
                    identities: &claude_ids,
                    login: ProviderRecoveryLoginV1 {
                        login: &co_b.execution_profile(),
                        organization: Some(&org_b),
                    },
                },
            })
        };
        assert_eq!(
            check(Some(&global_policy)),
            AccountMoveBoundaryV1::OutsideGroup
        );
        assert_eq!(check(None), AccountMoveBoundaryV1::OtherOrganization);
        // Move co-a -> co-b (different orgs, not grouped globally) ALLOWED by set!
        assert_eq!(
            decide_account_move(AccountMoveBoundaryRequestV1 {
                set: &set,
                source_provider: &claude,
                source: CrossProviderMoveSideV1 {
                    policy: Some(&global_policy),
                    registered: &claude_reg,
                    identities: &claude_ids,
                    login: ProviderRecoveryLoginV1 {
                        login: &co_a.execution_profile(),
                        organization: Some(&org_a),
                    },
                },
                target_provider: &claude,
                target: CrossProviderMoveSideV1 {
                    policy: Some(&global_policy),
                    registered: &claude_reg,
                    identities: &claude_ids,
                    login: ProviderRecoveryLoginV1 {
                        login: &co_b.execution_profile(),
                        organization: Some(&org_b),
                    },
                },
            }),
            AccountMoveBoundaryV1::Allowed
        );

        // Move co-a -> personal (grouped globally!) REFUSED by set!
        assert_eq!(
            decide_account_move(AccountMoveBoundaryRequestV1 {
                set: &set,
                source_provider: &claude,
                source: CrossProviderMoveSideV1 {
                    policy: Some(&global_policy),
                    registered: &claude_reg,
                    identities: &claude_ids,
                    login: ProviderRecoveryLoginV1 {
                        login: &co_a.execution_profile(),
                        organization: Some(&org_a),
                    },
                },
                target_provider: &claude,
                target: CrossProviderMoveSideV1 {
                    policy: Some(&global_policy),
                    registered: &claude_reg,
                    identities: &claude_ids,
                    login: ProviderRecoveryLoginV1 {
                        login: &personal.execution_profile(),
                        organization: Some(&org_p),
                    },
                },
            }),
            AccountMoveBoundaryV1::OutsideProjectSet
        );

        // Effective recovery policy lists `co-a` and `co-b` (even though neither was on
        // global `policy.accounts`), drops `personal`, clears `groups`, and puts `cx-co`
        // (not `cx-p`) in `go_on_with` because Codex was enabled in global `go_on_with`.
        let effective = effective_recovery_policy(
            &set,
            &global_policy,
            &claude_reg,
            &[],
            &claude_ids,
            &[GoOnProviderInputsV1 {
                provider_id: &codex,
                registered: &codex_reg,
                names: &[],
                identities: &codex_ids,
            }],
        );
        let ids: Vec<&str> = effective
            .accounts
            .iter()
            .map(|a| a.profile.reference_id.as_str())
            .collect();
        assert_eq!(ids, vec!["co-a", "co-b"]);
        assert!(effective.groups.is_empty());
        let go_on_ids: Vec<&str> = effective
            .go_on_with
            .iter()
            .map(|a| a.profile.reference_id.as_str())
            .collect();
        assert_eq!(go_on_ids, vec!["cx-co"]);

        // Without Codex in global `go_on_with`, effective `go_on_with` stays empty even
        // though `cx-co` is in the project's set.
        let mut no_go_on = global_policy.clone();
        no_go_on.go_on_with.clear();
        let effective_no_go_on = effective_recovery_policy(
            &set,
            &no_go_on,
            &claude_reg,
            &[],
            &claude_ids,
            &[GoOnProviderInputsV1 {
                provider_id: &codex,
                registered: &codex_reg,
                names: &[],
                identities: &codex_ids,
            }],
        );
        assert!(effective_no_go_on.go_on_with.is_empty());
    }

    #[test]
    fn cross_project_intersection_and_project_move_subset_rules() {
        let claude = provider("claude");
        let a = profile("claude", "a", "gen-a");
        let b = profile("claude", "b", "gen-b");
        let c = profile("claude", "c", "gen-c");
        let reg = vec![a.clone(), b.clone(), c.clone()];
        let mut ids = ProviderRecoveryAccountIdentitiesV1::default();
        ids.insert_profile("a", "gen-a", "ua\0oa");
        ids.insert_profile("b", "gen-b", "ub\0ob");
        ids.insert_profile("c", "gen-c", "uc\0oc");

        let set_ab = EffectiveAccountSetV1::restricted(vec![
            entry("claude", "a", Some("ua\0oa")),
            entry("claude", "b", Some("ub\0ob")),
        ]);
        let set_bc = EffectiveAccountSetV1::restricted(vec![
            entry("claude", "b", Some("ub\0ob")),
            entry("claude", "c", Some("uc\0oc")),
        ]);
        let set_a = EffectiveAccountSetV1::restricted(vec![entry("claude", "a", Some("ua\0oa"))]);
        let set_c = EffectiveAccountSetV1::restricted(vec![entry("claude", "c", Some("uc\0oc"))]);

        // Intersecting the same set keeps its constituent list once.
        let same = set_ab.clone().intersect(set_ab.clone());
        assert_eq!(same.restrictions().map(<[_]>::len), Some(1));

        // Intersection {a, b} ∩ {b, c} allows only `b`.
        let inter = set_ab.clone().intersect(set_bc.clone());
        assert!(!inter.allows_login(&claude, &a.execution_profile(), &reg, &ids));
        assert!(inter.allows_login(&claude, &b.execution_profile(), &reg, &ids));
        assert!(!inter.allows_login(&claude, &c.execution_profile(), &reg, &ids));

        // Disjoint intersection {a} ∩ {c} allows nothing.
        let disjoint = set_a.clone().intersect(set_c.clone());
        assert!(!disjoint.has_any_allowed_login_for_provider(&claude, &reg, &ids, true));

        let mut reg_map = BTreeMap::new();
        reg_map.insert(claude.clone(), reg);
        let mut id_map = BTreeMap::new();
        id_map.insert(claude.clone(), ids);

        // Moving from {a, b} to {a} while on `a` (narrowing) -> allowed.
        assert_eq!(
            project_move_allowed_without_person(
                &set_ab,
                &set_a,
                &claude,
                &a.execution_profile(),
                &reg_map,
                &id_map,
            ),
            ProjectMoveCheckV1::Allowed
        );
        // Moving from {a, b} to {a} while on `b` -> current account not allowed.
        assert_eq!(
            project_move_allowed_without_person(
                &set_ab,
                &set_a,
                &claude,
                &b.execution_profile(),
                &reg_map,
                &id_map,
            ),
            ProjectMoveCheckV1::CurrentAccountNotAllowed
        );
        // Moving from {a} to {c} (disjoint: neither subset nor allowing `a`) ->
        // current account not allowed takes precedence over widens.
        assert_eq!(
            project_move_allowed_without_person(
                &set_a,
                &set_c,
                &claude,
                &a.execution_profile(),
                &reg_map,
                &id_map,
            ),
            ProjectMoveCheckV1::CurrentAccountNotAllowed
        );
        // Moving from {a} to {a, b} (widening) -> refused!
        assert_eq!(
            project_move_allowed_without_person(
                &set_a,
                &set_ab,
                &claude,
                &a.execution_profile(),
                &reg_map,
                &id_map,
            ),
            ProjectMoveCheckV1::WidensAccountSet
        );
        // Moving from {a} to Unrestricted (widening) -> refused!
        assert_eq!(
            project_move_allowed_without_person(
                &set_a,
                &EffectiveAccountSetV1::Unrestricted,
                &claude,
                &a.execution_profile(),
                &reg_map,
                &id_map,
            ),
            ProjectMoveCheckV1::WidensAccountSet
        );
        // Moving from Unrestricted to {a} while on `a` -> allowed.
        assert_eq!(
            project_move_allowed_without_person(
                &EffectiveAccountSetV1::Unrestricted,
                &set_a,
                &claude,
                &a.execution_profile(),
                &reg_map,
                &id_map,
            ),
            ProjectMoveCheckV1::Allowed
        );
    }
}

#[cfg(test)]
mod keep_tests {
    use super::*;
    #[test]
    fn keep_matches_slot_or_identity_and_intersects_lists_without_granting_access() {
        let provider = ProviderIdV1::new("claude").unwrap();
        let project = ProjectIdV1::new("notes").unwrap();
        let account = |id: &str, identity: &str| ProjectAllowedAccountV1 {
            provider_id: provider.clone(),
            account_id: id.into(),
            provider_identity: Some(identity.into()),
        };
        let keep = |account, project_ids| AccountKeepRecordV1 {
            schema_version: 1,
            account,
            project_ids,
            updated_at_ms: 0,
        };
        let first = keep(account("slot", "original"), vec![project.clone()]);
        let second = keep(
            account("alias", "original"),
            vec![ProjectIdV1::new("cedar").unwrap()],
        );
        let mut ids = ProviderRecoveryAccountIdentitiesV1::default();
        let mut registered = Vec::new();
        for (id, identity) in [
            ("slot", "new"),
            ("alias", "original"),
            ("other", "original"),
            ("unknown", ""),
        ] {
            registered.push(ProviderCredentialProfileV1 {
                schema_version: 1,
                provider_id: provider.clone(),
                reference_id: id.into(),
                credential_generation: id.into(),
            });
            if !identity.is_empty() {
                ids.insert_profile(id, id, identity);
            }
        }
        let allowed = |set: &EffectiveAccountSetV1| {
            registered
                .iter()
                .map(|a| set.allows_login(&provider, &a.execution_profile(), &registered, &ids))
                .collect::<Vec<_>>()
        };
        let set = EffectiveAccountSetV1::default().with_keeps(None, vec![first.clone()], vec![]);
        assert!(!set.is_restricted());
        assert_eq!(allowed(&set), [false, false, false, true]);
        // A credential generation alone cannot identify the provider account.
        let mut unknown = registered[3].clone();
        unknown
            .credential_generation
            .clone_from(&registered[0].credential_generation);
        assert!(set.allows_login(
            &provider,
            &unknown.execution_profile(),
            &registered,
            &ProviderRecoveryAccountIdentitiesV1::default(),
        ));
        let set = EffectiveAccountSetV1::default().with_keeps(
            Some(&project),
            vec![first.clone(), second],
            vec![],
        );
        assert_eq!(allowed(&set), [true, false, false, true]);
        let set = EffectiveAccountSetV1::restricted(vec![]).with_keeps(
            Some(&project),
            vec![first],
            vec![],
        );
        assert_eq!(allowed(&set), [false; 4]);
    }
}
