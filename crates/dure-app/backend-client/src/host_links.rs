//! Which app SSH Host each backend profile is the backend of (#1949).
//!
//! `dure profiles add --host` and `dure backend install --host` record the
//! Host a profile was pinned for in `backend-hosts.json`, beside the profile
//! catalog (`cli/lib/backend-host-links.mjs`). The app reads it to tell which
//! profile is a Host's backend. A link may carry fields this release doesn't
//! know: a later one adds the backend's instance there.
use std::path::Path;

use serde::Deserialize;

use crate::{DureBackendTransportError, ssh_references, valid_profile_id};

pub const HOST_LINKS_FILE: &str = "backend-hosts.json";
/// As many as the profile catalog holds.
const MAX_LINKS: usize = 32;
/// A Host ID as the app makes them: one registered from an SSH config alias
/// carries the alias in hex, and aliases run to 512 bytes.
const MAX_HOST_ID_BYTES: usize = 2048;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Catalog {
    schema_version: u16,
    kind: String,
    links: Vec<Link>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Link {
    profile_id: String,
    host_id: String,
}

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
/// profile, and one profile one Host.
pub(crate) fn parse_host_links(
    source: &[u8],
) -> Result<Vec<(String, String)>, DureBackendTransportError> {
    let catalog: Catalog =
        serde_json::from_slice(source).map_err(|_| ssh_references::unavailable())?;
    if catalog.schema_version != 1
        || catalog.kind != "dure.backend_hosts"
        || catalog.links.len() > MAX_LINKS
    {
        return Err(ssh_references::unavailable());
    }
    let mut links: Vec<(String, String)> = Vec::with_capacity(catalog.links.len());
    for link in catalog.links {
        if !valid_profile_id(&link.profile_id)
            || !valid_app_ssh_host_id(&link.host_id)
            || links
                .iter()
                .any(|(profile, host)| *profile == link.profile_id || *host == link.host_id)
        {
            return Err(ssh_references::unavailable());
        }
        links.push((link.profile_id, link.host_id));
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
            let error = parse_host_links(case["catalog"].to_string().as_bytes()).unwrap_err();
            assert_eq!(
                error.code, "backend_transport_reference_unavailable",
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
    }
}
