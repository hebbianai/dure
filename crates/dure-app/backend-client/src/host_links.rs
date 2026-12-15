//! Which app SSH Host each backend profile is the backend of (#1949).
//!
//! `dure profiles add --host` and `dure backend install --host` record the
//! Host a profile was pinned for in `backend-hosts.json`, beside the profile
//! catalog (`cli/lib/backend-host-links.mjs`). The app reads it to tell which
//! profile is a Host's backend. A link may carry fields this release doesn't
//! know: a later one adds the backend's instance there.
use std::path::Path;

use serde_json::Value;

use crate::{DureBackendTransportError, ssh_references, valid_profile_id};

pub const HOST_LINKS_FILE: &str = "backend-hosts.json";
/// As many as the profile catalog holds.
const MAX_LINKS: usize = 32;
/// A Host ID as the app makes them: one registered from an SSH config alias
/// carries the alias in hex, and aliases run to 512 bytes.
const MAX_HOST_ID_BYTES: usize = 2048;

/// An app SSH Host ID: letters, digits, `-` and `_`, never starting with
/// `-`, as `isDureSshHostIdV1` in the CLI's protocol identity has it.
pub fn valid_app_ssh_host_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_HOST_ID_BYTES
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

/// Profile ID → the app SSH Host it is the backend of. One Host has one
/// profile, and one profile one Host. Read as the CLI's `JSON.parse` reads
/// it: objects only, a number for the version, the last of a repeated key,
/// and any field a later release added to a link.
pub(crate) fn parse_host_links(
    source: &[u8],
) -> Result<Vec<(String, String)>, DureBackendTransportError> {
    let value: Value = serde_json::from_slice(source).map_err(|_| ssh_references::unavailable())?;
    let catalog = value
        .as_object()
        .filter(|catalog| catalog.len() == 3)
        .filter(|catalog| catalog.get("schemaVersion").and_then(Value::as_f64) == Some(1.0))
        .filter(|catalog| catalog.get("kind").and_then(Value::as_str) == Some("dure.backend_hosts"))
        .and_then(|catalog| catalog.get("links"))
        .and_then(Value::as_array)
        .filter(|links| links.len() <= MAX_LINKS)
        .ok_or_else(ssh_references::unavailable)?;
    let mut links: Vec<(String, String)> = Vec::with_capacity(catalog.len());
    for link in catalog {
        let field = |name: &str| {
            link.as_object()
                .and_then(|link| link.get(name))
                .and_then(Value::as_str)
        };
        let (Some(profile_id), Some(host_id)) = (field("profileId"), field("hostId")) else {
            return Err(ssh_references::unavailable());
        };
        if !valid_profile_id(profile_id)
            || !valid_app_ssh_host_id(host_id)
            || links
                .iter()
                .any(|(profile, host)| profile == profile_id || host == host_id)
        {
            return Err(ssh_references::unavailable());
        }
        links.push((profile_id.to_string(), host_id.to_string()));
    }
    Ok(links)
}

/// Every link the catalog under `root` holds; none where it has no
/// `backend-hosts.json`.
pub fn host_links(root: &Path) -> Result<Vec<(String, String)>, DureBackendTransportError> {
    match ssh_references::read_catalog(&root.join(HOST_LINKS_FILE))? {
        Some(source) => parse_host_links(&source),
        None => Ok(Vec::new()),
    }
}

/// The links a profile listing goes by: none where the file can't be read
/// (a later release's format, a hand edit, one another account could have
/// written). Links only narrow which profile is a Host's backend, so without
/// them each profile is matched by address, as before links, and the list
/// stays whole. The second value says why none were read.
pub fn host_links_or_none(
    root: &Path,
) -> (Vec<(String, String)>, Option<DureBackendTransportError>) {
    match host_links(root) {
        Ok(links) => (links, None),
        Err(error) => (Vec::new(), Some(error)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::os::unix::fs::PermissionsExt as _;

    /// Cases the CLI's `backend-host-links.mjs` is held to as well.
    fn shared() -> Value {
        serde_json::from_str(include_str!("../testdata/backend-hosts.json")).unwrap()
    }

    #[test]
    fn shared_link_catalogs_are_read_and_refused_alike() {
        let shared = shared();
        let accepted =
            parse_host_links(shared["accepted"]["catalog"].to_string().as_bytes()).unwrap();
        let expected: Vec<(String, String)> =
            serde_json::from_value(shared["accepted"]["links"].clone()).unwrap();
        assert_eq!(accepted, expected);
        for case in shared["refused"].as_array().unwrap() {
            let source = case["source"]
                .as_str()
                .map_or_else(|| case["catalog"].to_string(), str::to_string);
            let error = parse_host_links(source.as_bytes()).unwrap_err();
            assert_eq!(
                error.code, "backend_transport_reference_unavailable",
                "{}",
                case["name"]
            );
        }
        for case in shared["acceptedSources"].as_array().unwrap() {
            let expected: Vec<(String, String)> =
                serde_json::from_value(case["links"].clone()).unwrap();
            assert_eq!(
                parse_host_links(case["source"].as_str().unwrap().as_bytes()).unwrap(),
                expected,
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn a_root_without_links_has_none_and_an_unsafe_catalog_is_refused() {
        let root = tempfile::tempdir().unwrap();
        assert_eq!(host_links(root.path()).unwrap(), []);

        let path = root.path().join(HOST_LINKS_FILE);
        std::fs::write(&path, shared()["accepted"]["catalog"].to_string()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(host_links(root.path()).unwrap().len(), 2);

        // Another account could have written it.
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        assert_eq!(
            host_links(root.path()).unwrap_err().code,
            "backend_transport_reference_unavailable"
        );
        // A listing goes by no links then, and says why.
        let (links, why) = host_links_or_none(root.path());
        assert_eq!(links, []);
        assert_eq!(why.unwrap().code, "backend_transport_reference_unavailable");
    }

    #[test]
    fn a_later_link_format_leaves_a_listing_without_links() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join(HOST_LINKS_FILE);
        std::fs::write(
            &path,
            r#"{"schemaVersion":2,"kind":"dure.backend_hosts","links":[]}"#,
        )
        .unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(host_links(root.path()).is_err());
        let (links, why) = host_links_or_none(root.path());
        assert_eq!(links, []);
        assert!(why.is_some());

        std::fs::remove_file(&path).unwrap();
        let (links, why) = host_links_or_none(root.path());
        assert_eq!(links, []);
        assert!(why.is_none());
    }
}
