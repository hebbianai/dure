use std::collections::{BTreeMap, BTreeSet};
use std::sync::LazyLock;

use dure_app::MAX_ADVERTISED_BACKEND_CAPABILITIES_V1;
use serde::Deserialize;

const SOURCE: &str = include_str!("../../../../cli/lib/control-plane-build-identity.json");
/// The Dure release this backend ships in. The build id above changes only
/// with the protocol, so two releases apart can share it; the release version
/// is what tells a client its backend missed fixes.
const RELEASE_SOURCE: &str = include_str!("../../../../cli/package.json");
const MAX_SAFE_SEQUENCE: u64 = 9_007_199_254_740_991;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct BuildIdentityManifest {
    schema_version: u16,
    current_build_id: String,
    previous_build_id: String,
    identity: IdentityManifest,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IdentityManifest {
    api_version: String,
    kind: String,
    capabilities: Vec<String>,
    /// What a build for one platform says beyond `capabilities`, by
    /// [`std::env::consts::OS`]: work only that platform's backend does.
    #[serde(default)]
    platform_capabilities: BTreeMap<String, Vec<String>>,
}

/// The platforms a manifest may name. The CLI reads the same names
/// (`cli/lib/control-plane-contract.mjs`).
const PLATFORMS: [&str; 3] = ["linux", "macos", "windows"];

static BUILD_IDENTITY: LazyLock<BuildIdentityManifest> = LazyLock::new(|| {
    parse(SOURCE).unwrap_or_else(|error| panic!("invalid control-plane build identity: {error}"))
});

/// This build's list: the shared one, then its own platform's names.
static CAPABILITIES: LazyLock<Vec<String>> = LazyLock::new(|| {
    let list = capabilities_for(&BUILD_IDENTITY, std::env::consts::OS);
    // Not every platform offers what is kept for the person. Unit tests stand
    // in for the app there, so they reach it on each.
    #[cfg(test)]
    let list = {
        let mut list = list;
        for name in [
            "agent_runtime.pr_review.person_answer.v1",
            dure_backend_client::APP_ANSWERS_CAPABILITY,
        ] {
            if !list.iter().any(|listed| listed == name) {
                list.push(name.into());
            }
        }
        list
    };
    list
});

/// What a build for `platform` advertises: the shared list, then the names
/// that platform's own entry adds, each list in its manifest order.
fn capabilities_for(manifest: &BuildIdentityManifest, platform: &str) -> Vec<String> {
    let identity = &manifest.identity;
    identity
        .capabilities
        .iter()
        .chain(
            identity
                .platform_capabilities
                .get(platform)
                .into_iter()
                .flatten(),
        )
        .cloned()
        .collect()
}

static RELEASE_VERSION: LazyLock<String> = LazyLock::new(|| {
    parse_release_version(RELEASE_SOURCE)
        .unwrap_or_else(|| panic!("invalid Dure release version in cli/package.json"))
});

/// `major.minor.patch` with no leading zeros: the form releases are tagged in.
fn parse_release_version(source: &str) -> Option<String> {
    let manifest: serde_json::Value = serde_json::from_str(source).ok()?;
    let version = manifest.get("version")?.as_str()?;
    release_number(version).then(|| version.to_owned())
}

pub(crate) fn release_number(version: &str) -> bool {
    let parts = version.split('.').collect::<Vec<_>>();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 9
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && (part == &"0" || !part.starts_with('0'))
        })
}

fn safe_token(value: &str) -> bool {
    let bytes = value.as_bytes();
    !bytes.is_empty()
        && bytes.len() <= 256
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..].iter().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'+' | b'/' | b'-')
        })
}

fn build_sequence(value: &str) -> Option<u64> {
    let versioned = value.strip_prefix("dure-control-plane/v")?;
    let (sequence, suffix) = versioned.split_once('-')?;
    if !safe_token(value)
        || sequence.starts_with('0')
        || !sequence.bytes().all(|byte| byte.is_ascii_digit())
        || suffix.is_empty()
        || !suffix.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'/' | b'-')
        })
    {
        return None;
    }
    sequence
        .parse()
        .ok()
        .filter(|sequence| *sequence <= MAX_SAFE_SEQUENCE)
}

fn parse(source: &str) -> Result<BuildIdentityManifest, String> {
    let manifest: BuildIdentityManifest =
        serde_json::from_str(source).map_err(|error| error.to_string())?;
    let capabilities = &manifest.identity.capabilities;
    let Some(current_sequence) = build_sequence(&manifest.current_build_id) else {
        return Err("current build id is invalid".into());
    };
    let Some(previous_sequence) = build_sequence(&manifest.previous_build_id) else {
        return Err("previous build id is invalid".into());
    };
    if manifest.schema_version != 1
        || previous_sequence >= current_sequence
        || !safe_token(&manifest.identity.api_version)
        || !safe_token(&manifest.identity.kind)
        || capabilities.is_empty()
        || capabilities.len() > MAX_ADVERTISED_BACKEND_CAPABILITIES_V1
        || capabilities
            .iter()
            .any(|capability| !safe_token(capability))
        || capabilities.iter().collect::<BTreeSet<_>>().len() != capabilities.len()
    {
        return Err("manifest fields are invalid".into());
    }
    for (platform, added) in &manifest.identity.platform_capabilities {
        if !PLATFORMS.contains(&platform.as_str())
            || added.is_empty()
            || added
                .iter()
                .any(|capability| !safe_token(capability) || capabilities.contains(capability))
            || added.iter().collect::<BTreeSet<_>>().len() != added.len()
            || capabilities.len() + added.len() > MAX_ADVERTISED_BACKEND_CAPABILITIES_V1
        {
            return Err(format!("the {platform} capabilities are invalid"));
        }
    }
    Ok(manifest)
}

pub(super) fn current_build_id() -> &'static str {
    &BUILD_IDENTITY.current_build_id
}

pub(super) fn identity_api_version() -> &'static str {
    &BUILD_IDENTITY.identity.api_version
}

pub(super) fn identity_kind() -> &'static str {
    &BUILD_IDENTITY.identity.kind
}

pub(super) fn capabilities() -> &'static [String] {
    &CAPABILITIES
}

pub(crate) fn release_version() -> &'static str {
    &RELEASE_VERSION
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repository_manifest_is_strict_and_complete() {
        let manifest = parse(SOURCE).unwrap();
        assert_eq!(manifest.schema_version, 1);
        assert_ne!(manifest.current_build_id, manifest.previous_build_id);
        assert!(!manifest.identity.capabilities.is_empty());
    }

    #[test]
    fn a_manifest_lists_no_more_than_the_advertised_limit() {
        let mut manifest: serde_json::Value = serde_json::from_str(SOURCE).unwrap();
        // The shared list alone: a platform's own names count against the
        // same limit, which the platform entry's test covers.
        manifest["identity"]
            .as_object_mut()
            .unwrap()
            .remove("platformCapabilities");
        let listing = |count: usize| {
            (0..count)
                .map(|index| format!("capability.{index}"))
                .collect::<Vec<_>>()
        };
        manifest["identity"]["capabilities"] =
            serde_json::json!(listing(MAX_ADVERTISED_BACKEND_CAPABILITIES_V1));
        assert!(parse(&manifest.to_string()).is_ok());
        manifest["identity"]["capabilities"] =
            serde_json::json!(listing(MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 + 1));
        assert!(parse(&manifest.to_string()).is_err());
    }

    fn with_platforms(platforms: serde_json::Value) -> Result<BuildIdentityManifest, String> {
        let mut manifest: serde_json::Value = serde_json::from_str(SOURCE).unwrap();
        manifest["identity"]["capabilities"] = serde_json::json!(["shared.one", "shared.two"]);
        manifest["identity"]["platformCapabilities"] = platforms;
        parse(&manifest.to_string())
    }

    #[test]
    fn a_platform_build_says_the_shared_list_then_its_own_names() {
        let manifest =
            with_platforms(serde_json::json!({ "linux": ["linux.only", "linux.also"] })).unwrap();
        assert_eq!(
            capabilities_for(&manifest, "linux"),
            ["shared.one", "shared.two", "linux.only", "linux.also"]
        );
        for platform in ["macos", "windows"] {
            assert_eq!(
                capabilities_for(&manifest, platform),
                ["shared.one", "shared.two"]
            );
        }
        let empty = with_platforms(serde_json::json!({})).unwrap();
        assert_eq!(
            capabilities_for(&empty, "linux"),
            ["shared.one", "shared.two"]
        );
    }

    #[test]
    fn a_platform_entry_is_refused_unless_it_adds_new_names_within_the_limit() {
        let too_many = (0..MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 - 1)
            .map(|index| format!("linux.{index}"))
            .collect::<Vec<_>>();
        for platforms in [
            serde_json::json!({ "freebsd": ["bsd.only"] }),
            serde_json::json!({ "linux": [] }),
            serde_json::json!({ "linux": ["shared.one"] }),
            serde_json::json!({ "linux": ["linux.only", "linux.only"] }),
            serde_json::json!({ "linux": ["not a token"] }),
            serde_json::json!({ "linux": too_many }),
            serde_json::json!(["linux.only"]),
            serde_json::json!(null),
            serde_json::json!({ "darwin": ["macos.only"] }),
        ] {
            assert!(with_platforms(platforms.clone()).is_err(), "{platforms}");
        }
        let at_the_limit = (0..MAX_ADVERTISED_BACKEND_CAPABILITIES_V1 - 2)
            .map(|index| format!("linux.{index}"))
            .collect::<Vec<_>>();
        assert!(with_platforms(serde_json::json!({ "linux": at_the_limit })).is_ok());
    }

    #[test]
    fn the_release_version_is_the_cli_package_version() {
        let manifest: serde_json::Value = serde_json::from_str(RELEASE_SOURCE).unwrap();
        assert_eq!(release_version(), manifest["version"].as_str().unwrap());
        assert!(
            capabilities()
                .iter()
                .any(|capability| capability == "backend.release.v1")
        );
    }

    #[test]
    fn a_release_version_is_major_minor_patch_only() {
        for (version, accepted) in [
            ("0.2.86", true),
            ("10.0.0", true),
            ("0.2", false),
            ("0.2.86-beta.1", false),
            ("0.02.1", false),
            ("v0.2.86", false),
            ("", false),
        ] {
            let source = serde_json::json!({ "version": version }).to_string();
            assert_eq!(
                parse_release_version(&source).is_some(),
                accepted,
                "{version}"
            );
        }
        assert_eq!(parse_release_version(r#"{"name":"dure"}"#), None);
    }

    #[test]
    fn dispatch_stop_lifecycle_is_advertised_as_one_backend_contract() {
        for operation in [
            "dispatch.stop.preview",
            "dispatch.stop.apply",
            "dispatch.stop.status",
        ] {
            assert!(
                capabilities()
                    .iter()
                    .any(|capability| capability == operation),
                "control-plane build identity does not advertise {operation}",
            );
        }
    }
}
