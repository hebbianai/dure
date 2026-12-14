use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fmt;

use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};

use crate::{ProviderIdV1, ProviderPermissionModeV1};

pub const PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1: u16 = 1;
/// The version whose entries also carry launch features. A reader or writer
/// of version 1 never sees them, and its writes keep them.
pub const PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2: u16 = 2;
const MAX_PROVIDER_DEFAULTS: usize = 64;
const MAX_PROVIDER_LAUNCH_FEATURES: usize = 16;
const MAX_PROVIDER_LAUNCH_FEATURE_BYTES: usize = 64;
static NO_LAUNCH_FEATURES: BTreeSet<ProviderLaunchFeatureIdV1> = BTreeSet::new();

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderLaunchPermissionModeV1 {
    RequireApprovals,
    BypassApprovals,
}

impl ProviderLaunchPermissionModeV1 {
    pub fn from_concrete(permission_mode: &ProviderPermissionModeV1) -> Self {
        match permission_mode {
            // Auto-edit and plan mode still require approvals for anything
            // beyond workspace edits, so the coarse launch-default projection
            // keeps them on the approvals side.
            ProviderPermissionModeV1::Default
            | ProviderPermissionModeV1::AutoEdit
            | ProviderPermissionModeV1::Plan => Self::RequireApprovals,
            ProviderPermissionModeV1::SkipPermissions => Self::BypassApprovals,
        }
    }

    pub fn concrete(self) -> ProviderPermissionModeV1 {
        match self {
            Self::RequireApprovals => ProviderPermissionModeV1::Default,
            Self::BypassApprovals => ProviderPermissionModeV1::SkipPermissions,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::RequireApprovals => "require_approvals",
            Self::BypassApprovals => "bypass_approvals",
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderLaunchPermissionOverrideV1 {
    RequireApprovals,
    AutoEdit,
    BypassApprovals,
}

impl ProviderLaunchPermissionOverrideV1 {
    pub fn from_concrete(permission_mode: &ProviderPermissionModeV1) -> Self {
        match permission_mode {
            // Plan mode is a pane-level runtime selection, not a launch
            // override; schedules and workflow graphs never carry it.
            ProviderPermissionModeV1::Default | ProviderPermissionModeV1::Plan => {
                Self::RequireApprovals
            }
            ProviderPermissionModeV1::AutoEdit => Self::AutoEdit,
            ProviderPermissionModeV1::SkipPermissions => Self::BypassApprovals,
        }
    }

    pub fn concrete(self) -> ProviderPermissionModeV1 {
        match self {
            Self::RequireApprovals => ProviderPermissionModeV1::Default,
            Self::AutoEdit => ProviderPermissionModeV1::AutoEdit,
            Self::BypassApprovals => ProviderPermissionModeV1::SkipPermissions,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::RequireApprovals => "require_approvals",
            Self::AutoEdit => "auto_edit",
            Self::BypassApprovals => "bypass_approvals",
        }
    }
}

/// A provider feature Dure turns on when it launches the provider, such as
/// Claude Code's experimental Code Mode. The provider adapter's reviewed table
/// says which exist and what each sets; the document keeps only their names.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ProviderLaunchFeatureIdV1(String);

impl ProviderLaunchFeatureIdV1 {
    pub fn new(value: impl Into<String>) -> Result<Self, ProviderLaunchDefaultsContractErrorV1> {
        let value = value.into();
        let mut bytes = value.bytes();
        if value.len() > MAX_PROVIDER_LAUNCH_FEATURE_BYTES
            || !bytes.next().is_some_and(|byte| byte.is_ascii_lowercase())
            || !bytes.all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
        {
            return Err(invalid(
                "features",
                "must be lowercase letters, digits and underscores",
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ProviderLaunchFeatureIdV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        Self::new(String::deserialize(deserializer)?).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderLaunchDefaultV1 {
    pub permission_mode: ProviderLaunchPermissionModeV1,
    /// The launch features turned on for this provider. Absent when none
    /// are, so an entry without them reads as version 1 wrote it.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub features: BTreeSet<ProviderLaunchFeatureIdV1>,
}

impl ProviderLaunchDefaultV1 {
    pub fn new(permission_mode: ProviderLaunchPermissionModeV1) -> Self {
        Self {
            permission_mode,
            features: BTreeSet::new(),
        }
    }
}

#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(transparent)]
pub struct ProviderLaunchDefaultsFingerprintV1(String);

impl ProviderLaunchDefaultsFingerprintV1 {
    pub fn new(value: impl Into<String>) -> Result<Self, ProviderLaunchDefaultsContractErrorV1> {
        let value = value.into();
        if value.len() != 71
            || !value.starts_with("sha256:")
            || !value[7..]
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(invalid(
                "fingerprint",
                "must be sha256: followed by 64 lowercase hexadecimal characters",
            ));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl<'de> Deserialize<'de> for ProviderLaunchDefaultsFingerprintV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let value = String::deserialize(deserializer)?;
        Self::new(value).map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderLaunchDefaultsV1 {
    pub schema_version: u16,
    pub revision: u64,
    pub defaults: BTreeMap<ProviderIdV1, ProviderLaunchDefaultV1>,
    pub fingerprint: ProviderLaunchDefaultsFingerprintV1,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ProviderLaunchDefaultsWireV1 {
    schema_version: u16,
    revision: u64,
    defaults: BTreeMap<ProviderIdV1, ProviderLaunchDefaultV1>,
    fingerprint: ProviderLaunchDefaultsFingerprintV1,
}

impl<'de> Deserialize<'de> for ProviderLaunchDefaultsV1 {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let wire = ProviderLaunchDefaultsWireV1::deserialize(deserializer)?;
        let document = Self {
            schema_version: wire.schema_version,
            revision: wire.revision,
            defaults: wire.defaults,
            fingerprint: wire.fingerprint,
        };
        document.validate().map_err(serde::de::Error::custom)?;
        Ok(document)
    }
}

impl ProviderLaunchDefaultsV1 {
    /// The document of these defaults, in the oldest version that carries
    /// them: version 2 only once a provider has a launch feature on.
    pub fn new(
        revision: u64,
        defaults: BTreeMap<ProviderIdV1, ProviderLaunchDefaultV1>,
    ) -> Result<Self, ProviderLaunchDefaultsContractErrorV1> {
        validate_defaults(&defaults)?;
        Ok(Self {
            schema_version: carrying_version(&defaults),
            revision,
            fingerprint: fingerprint(&defaults),
            defaults,
        })
    }

    pub fn empty() -> Self {
        Self::new(0, BTreeMap::new()).expect("the empty provider defaults document is valid")
    }

    pub fn validate(&self) -> Result<(), ProviderLaunchDefaultsContractErrorV1> {
        validate_versioned_defaults(self.schema_version, &self.defaults)?;
        if self.fingerprint != fingerprint(&self.defaults) {
            return Err(invalid(
                "fingerprint",
                "does not bind the exact provider defaults document",
            ));
        }
        Ok(())
    }

    /// What a reader of `schema_version` reads: version 1 knows no launch
    /// features, so its document leaves them out and binds what is left.
    pub fn for_reader(
        &self,
        schema_version: u16,
    ) -> Result<Self, ProviderLaunchDefaultsContractErrorV1> {
        validate_schema_version(schema_version)?;
        if schema_version >= self.schema_version {
            return Ok(self.clone());
        }
        let defaults = self
            .defaults
            .iter()
            .map(|(provider_id, entry)| {
                (
                    provider_id.clone(),
                    ProviderLaunchDefaultV1::new(entry.permission_mode),
                )
            })
            .collect();
        Self::new(self.revision, defaults)
    }

    /// The launch features a launch of `provider_id` turns on.
    pub fn launch_features(
        &self,
        provider_id: &ProviderIdV1,
    ) -> &BTreeSet<ProviderLaunchFeatureIdV1> {
        self.defaults
            .get(provider_id)
            .map_or(&NO_LAUNCH_FEATURES, |entry| &entry.features)
    }

    pub fn resolve_permission_mode(
        &self,
        provider_id: &ProviderIdV1,
        permission_override: Option<ProviderLaunchPermissionOverrideV1>,
    ) -> ProviderPermissionModeV1 {
        permission_override.map_or_else(
            || {
                self.defaults
                    .get(provider_id)
                    .map_or(ProviderPermissionModeV1::Default, |entry| {
                        entry.permission_mode.concrete()
                    })
            },
            ProviderLaunchPermissionOverrideV1::concrete,
        )
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderLaunchDefaultsPutRequestV1 {
    pub schema_version: u16,
    pub idempotency_key: String,
    pub expected_revision: u64,
    pub defaults: BTreeMap<ProviderIdV1, ProviderLaunchDefaultV1>,
}

impl ProviderLaunchDefaultsPutRequestV1 {
    pub fn validate(&self) -> Result<(), ProviderLaunchDefaultsContractErrorV1> {
        validate_idempotency_key(&self.idempotency_key)?;
        validate_versioned_defaults(self.schema_version, &self.defaults)
    }

    /// The defaults this write leaves over `current`. A version 1 writer
    /// cannot see launch features, so each provider keeps the ones it has.
    pub fn defaults_over(
        &self,
        current: &ProviderLaunchDefaultsV1,
    ) -> BTreeMap<ProviderIdV1, ProviderLaunchDefaultV1> {
        if self.schema_version >= PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2 {
            return self.defaults.clone();
        }
        self.defaults
            .iter()
            .map(|(provider_id, entry)| {
                let mut entry = entry.clone();
                entry.features = current.launch_features(provider_id).clone();
                (provider_id.clone(), entry)
            })
            .collect()
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ProviderLaunchDefaultsPutDispositionV1 {
    Created,
    Updated,
    PreservedExisting,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderLaunchDefaultsPutReceiptV1 {
    pub schema_version: u16,
    pub idempotency_key: String,
    pub expected_revision: u64,
    pub disposition: ProviderLaunchDefaultsPutDispositionV1,
    pub document: ProviderLaunchDefaultsV1,
    pub updated_at_ms: i64,
}

impl ProviderLaunchDefaultsPutReceiptV1 {
    pub fn validate(&self) -> Result<(), ProviderLaunchDefaultsContractErrorV1> {
        validate_schema_version(self.schema_version)?;
        validate_idempotency_key(&self.idempotency_key)?;
        self.document.validate()?;
        if self.document.schema_version > self.schema_version {
            return Err(invalid(
                "document",
                "is newer than the receipt's reader can read",
            ));
        }
        if self.updated_at_ms < 0 {
            return Err(invalid("updatedAtMs", "must be non-negative"));
        }
        let valid_revision = match self.disposition {
            ProviderLaunchDefaultsPutDispositionV1::Created => {
                self.expected_revision == 0 && self.document.revision == 1
            }
            ProviderLaunchDefaultsPutDispositionV1::Updated => self
                .expected_revision
                .checked_add(1)
                .is_some_and(|revision| revision == self.document.revision),
            ProviderLaunchDefaultsPutDispositionV1::PreservedExisting => {
                self.expected_revision == 0 && self.document.revision > 0
            }
        };
        if !valid_revision {
            return Err(invalid(
                "disposition",
                "does not match the expected and resulting revisions",
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProviderLaunchDefaultsResolutionV1 {
    pub schema_version: u16,
    pub revision: u64,
    pub fingerprint: ProviderLaunchDefaultsFingerprintV1,
    pub permission_override: Option<ProviderLaunchPermissionOverrideV1>,
}

impl ProviderLaunchDefaultsResolutionV1 {
    pub fn from_document(
        document: &ProviderLaunchDefaultsV1,
        permission_override: Option<ProviderLaunchPermissionOverrideV1>,
    ) -> Self {
        Self {
            schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1,
            revision: document.revision,
            fingerprint: document.fingerprint.clone(),
            permission_override,
        }
    }

    pub fn validate(&self) -> Result<(), ProviderLaunchDefaultsContractErrorV1> {
        if self.schema_version != PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1 {
            return Err(invalid("schemaVersion", "must be version 1"));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProviderLaunchDefaultsContractErrorV1 {
    pub field: &'static str,
    pub reason: &'static str,
}

impl fmt::Display for ProviderLaunchDefaultsContractErrorV1 {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            formatter,
            "invalid provider launch defaults {}: {}",
            self.field, self.reason
        )
    }
}

impl Error for ProviderLaunchDefaultsContractErrorV1 {}

fn validate_schema_version(
    schema_version: u16,
) -> Result<(), ProviderLaunchDefaultsContractErrorV1> {
    if !(PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1..=PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2)
        .contains(&schema_version)
    {
        return Err(invalid("schemaVersion", "must be version 1 or 2"));
    }
    Ok(())
}

fn validate_defaults(
    defaults: &BTreeMap<ProviderIdV1, ProviderLaunchDefaultV1>,
) -> Result<(), ProviderLaunchDefaultsContractErrorV1> {
    if defaults.len() > MAX_PROVIDER_DEFAULTS {
        return Err(invalid("defaults", "contains too many providers"));
    }
    if defaults
        .values()
        .any(|entry| entry.features.len() > MAX_PROVIDER_LAUNCH_FEATURES)
    {
        return Err(invalid("features", "contains too many launch features"));
    }
    Ok(())
}

/// `defaults` within their bounds, in a version that can hold them.
fn validate_versioned_defaults(
    schema_version: u16,
    defaults: &BTreeMap<ProviderIdV1, ProviderLaunchDefaultV1>,
) -> Result<(), ProviderLaunchDefaultsContractErrorV1> {
    validate_schema_version(schema_version)?;
    validate_defaults(defaults)?;
    if schema_version < carrying_version(defaults) {
        return Err(invalid(
            "defaults",
            "carry launch features that version 1 cannot hold",
        ));
    }
    Ok(())
}

/// The oldest document version that holds `defaults`.
fn carrying_version(defaults: &BTreeMap<ProviderIdV1, ProviderLaunchDefaultV1>) -> u16 {
    if defaults.values().any(|entry| !entry.features.is_empty()) {
        PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2
    } else {
        PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1
    }
}

fn validate_idempotency_key(
    idempotency_key: &str,
) -> Result<(), ProviderLaunchDefaultsContractErrorV1> {
    if idempotency_key.is_empty()
        || idempotency_key.len() > 160
        || !idempotency_key
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'-'))
    {
        return Err(invalid("idempotencyKey", "must be a bounded stable token"));
    }
    Ok(())
}

fn fingerprint(
    defaults: &BTreeMap<ProviderIdV1, ProviderLaunchDefaultV1>,
) -> ProviderLaunchDefaultsFingerprintV1 {
    let mut digest = Sha256::new();
    digest.update(b"dure.provider_launch_defaults/v1\0");
    for (provider_id, entry) in defaults {
        digest.update((provider_id.as_str().len() as u64).to_be_bytes());
        digest.update(provider_id.as_str().as_bytes());
        digest.update([0]);
        digest.update(entry.permission_mode.as_str().as_bytes());
        digest.update([0]);
        // A lengths' leading byte is 0, so the marker cannot be mistaken for
        // the next provider, and an entry without features binds as before.
        for feature in &entry.features {
            digest.update(b"+");
            digest.update(feature.as_str().as_bytes());
            digest.update([0]);
        }
    }
    ProviderLaunchDefaultsFingerprintV1(format!("sha256:{:x}", digest.finalize()))
}

fn invalid(field: &'static str, reason: &'static str) -> ProviderLaunchDefaultsContractErrorV1 {
    ProviderLaunchDefaultsContractErrorV1 { field, reason }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_provider_requires_approvals_and_fingerprints_are_deterministic() {
        let provider = ProviderIdV1::new("codex").unwrap();
        let empty = ProviderLaunchDefaultsV1::empty();
        assert_eq!(
            empty.resolve_permission_mode(&provider, None),
            ProviderPermissionModeV1::Default
        );

        let defaults = BTreeMap::from([(
            provider.clone(),
            ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::BypassApprovals),
        )]);
        let first = ProviderLaunchDefaultsV1::new(1, defaults.clone()).unwrap();
        let second = ProviderLaunchDefaultsV1::new(9, defaults).unwrap();
        assert_eq!(first.fingerprint, second.fingerprint);
        assert_eq!(
            first.resolve_permission_mode(&provider, None),
            ProviderPermissionModeV1::SkipPermissions
        );
        assert_eq!(
            first.resolve_permission_mode(
                &provider,
                Some(ProviderLaunchPermissionOverrideV1::RequireApprovals),
            ),
            ProviderPermissionModeV1::Default
        );
    }

    fn code_mode() -> ProviderLaunchFeatureIdV1 {
        ProviderLaunchFeatureIdV1::new("experimental_code_mode").unwrap()
    }

    fn with_code_mode(permission_mode: ProviderLaunchPermissionModeV1) -> ProviderLaunchDefaultV1 {
        ProviderLaunchDefaultV1 {
            permission_mode,
            features: BTreeSet::from([code_mode()]),
        }
    }

    #[test]
    fn a_document_takes_version_2_only_once_a_launch_feature_is_on() {
        let claude = ProviderIdV1::new("claude").unwrap();
        let plain = BTreeMap::from([(
            claude.clone(),
            ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::BypassApprovals),
        )]);
        let plain = ProviderLaunchDefaultsV1::new(3, plain).unwrap();
        assert_eq!(
            plain.schema_version,
            PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1
        );
        // The fingerprint of an entry without features binds what version 1
        // bound, so documents stored before them stay valid.
        let mut version_1 = Sha256::new();
        version_1.update(b"dure.provider_launch_defaults/v1\0");
        version_1.update(6_u64.to_be_bytes());
        version_1.update(b"claude\0bypass_approvals\0");
        assert_eq!(
            plain.fingerprint.as_str(),
            format!("sha256:{:x}", version_1.finalize())
        );
        assert_eq!(
            serde_json::to_value(&plain.defaults).unwrap(),
            serde_json::json!({ "claude": { "permissionMode": "bypass_approvals" } })
        );

        let featured = ProviderLaunchDefaultsV1::new(
            3,
            BTreeMap::from([(
                claude.clone(),
                with_code_mode(ProviderLaunchPermissionModeV1::BypassApprovals),
            )]),
        )
        .unwrap();
        assert_eq!(
            featured.schema_version,
            PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2
        );
        assert_ne!(featured.fingerprint, plain.fingerprint);
        assert_eq!(
            featured.launch_features(&claude),
            &BTreeSet::from([code_mode()])
        );
        assert!(
            featured
                .launch_features(&ProviderIdV1::new("codex").unwrap())
                .is_empty()
        );
        assert_eq!(
            serde_json::to_value(&featured).unwrap()["defaults"],
            serde_json::json!({ "claude": {
                "permissionMode": "bypass_approvals",
                "features": ["experimental_code_mode"],
            } })
        );
    }

    #[test]
    fn a_version_1_reader_reads_the_defaults_without_launch_features() {
        let claude = ProviderIdV1::new("claude").unwrap();
        let featured = ProviderLaunchDefaultsV1::new(
            4,
            BTreeMap::from([(
                claude.clone(),
                with_code_mode(ProviderLaunchPermissionModeV1::RequireApprovals),
            )]),
        )
        .unwrap();
        let older = featured
            .for_reader(PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1)
            .unwrap();
        assert_eq!(
            older.schema_version,
            PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1
        );
        assert_eq!(older.revision, 4);
        assert!(older.launch_features(&claude).is_empty());
        older.validate().unwrap();
        assert_eq!(
            serde_json::to_value(&older).unwrap()["defaults"],
            serde_json::json!({ "claude": { "permissionMode": "require_approvals" } })
        );
        assert_eq!(
            featured
                .for_reader(PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2)
                .unwrap(),
            featured
        );
        assert!(featured.for_reader(3).is_err());

        // Version 1 cannot hold a feature, on the wire or in a write.
        let mut mislabeled = serde_json::to_value(&featured).unwrap();
        mislabeled["schemaVersion"] = serde_json::json!(1);
        assert!(serde_json::from_value::<ProviderLaunchDefaultsV1>(mislabeled).is_err());
        assert!(
            ProviderLaunchDefaultsPutRequestV1 {
                schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1,
                idempotency_key: "write-1".into(),
                expected_revision: 4,
                defaults: featured.defaults.clone(),
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn a_version_1_write_keeps_each_providers_launch_features() {
        let claude = ProviderIdV1::new("claude").unwrap();
        let codex = ProviderIdV1::new("codex").unwrap();
        let current = ProviderLaunchDefaultsV1::new(
            2,
            BTreeMap::from([(
                claude.clone(),
                with_code_mode(ProviderLaunchPermissionModeV1::RequireApprovals),
            )]),
        )
        .unwrap();
        let older = ProviderLaunchDefaultsPutRequestV1 {
            schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V1,
            idempotency_key: "older-writer".into(),
            expected_revision: 2,
            defaults: BTreeMap::from([
                (
                    claude.clone(),
                    ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::BypassApprovals),
                ),
                (
                    codex.clone(),
                    ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::BypassApprovals),
                ),
            ]),
        };
        older.validate().unwrap();
        assert_eq!(
            older.defaults_over(&current),
            BTreeMap::from([
                (
                    claude.clone(),
                    with_code_mode(ProviderLaunchPermissionModeV1::BypassApprovals),
                ),
                (
                    codex,
                    ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::BypassApprovals),
                ),
            ])
        );

        // A version 2 writer sees the features, so what it sends is exact.
        let newer = ProviderLaunchDefaultsPutRequestV1 {
            schema_version: PROVIDER_LAUNCH_DEFAULTS_SCHEMA_VERSION_V2,
            idempotency_key: "newer-writer".into(),
            expected_revision: 2,
            defaults: BTreeMap::from([(
                claude,
                ProviderLaunchDefaultV1::new(ProviderLaunchPermissionModeV1::RequireApprovals),
            )]),
        };
        newer.validate().unwrap();
        assert_eq!(newer.defaults_over(&current), newer.defaults);
    }

    #[test]
    fn launch_feature_names_are_bounded_tokens() {
        assert!(ProviderLaunchFeatureIdV1::new("experimental_code_mode").is_ok());
        for refused in ["", "Code", "code-mode", "_code", "1code", &"a".repeat(65)] {
            assert!(
                ProviderLaunchFeatureIdV1::new(refused).is_err(),
                "{refused}"
            );
        }
        let too_many = ProviderLaunchDefaultV1 {
            permission_mode: ProviderLaunchPermissionModeV1::RequireApprovals,
            features: (0..17)
                .map(|index| ProviderLaunchFeatureIdV1::new(format!("feature_{index}")).unwrap())
                .collect(),
        };
        assert!(
            ProviderLaunchDefaultsV1::new(
                1,
                BTreeMap::from([(ProviderIdV1::new("claude").unwrap(), too_many)])
            )
            .is_err()
        );
    }

    #[test]
    fn auto_edit_is_an_exact_one_run_override_not_a_coarse_provider_default() {
        let provider = ProviderIdV1::new("codex").unwrap();
        assert_eq!(
            ProviderLaunchDefaultsV1::empty().resolve_permission_mode(
                &provider,
                Some(ProviderLaunchPermissionOverrideV1::AutoEdit),
            ),
            ProviderPermissionModeV1::AutoEdit
        );

        assert!(
            serde_json::from_value::<ProviderLaunchDefaultV1>(serde_json::json!({
                "permissionMode": "auto_edit"
            }))
            .is_err()
        );
    }
}
