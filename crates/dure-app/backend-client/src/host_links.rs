//! Which app SSH Host each backend profile is the backend of (#1949).
//!
//! `dure profiles add --host` and `dure backend install --host` record the
//! Host a profile was pinned for in `backend-hosts.json`, beside the profile
//! catalog (`cli/lib/backend-host-links.mjs`). The app reads it to tell which
//! profile is a Host's backend. A link may carry fields this release doesn't
//! know. Each pin records there the instance and release it reached, and
//! `dure backend repin --if-updated` the update it followed (#1995), which
//! the app shows on the backend's row.
use std::path::Path;

use dure_app_protocol::valid_app_ssh_host_id;
use serde::Serialize;
use serde_json::Value;

use crate::{BackendProfile, DureBackendTransportError, ssh_references, valid_profile_id};

pub const HOST_LINKS_FILE: &str = "backend-hosts.json";
/// As many as the profile catalog holds.
const MAX_LINKS: usize = 32;

/// A backend profile's link to the app SSH Host it is the backend of.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct HostLink {
    pub profile_id: String,
    pub host_id: String,
    /// The generation the profile's last pin recorded, which the update
    /// below belongs to.
    pub generation: Option<String>,
    /// The update another computer made that the CLI followed by itself;
    /// none when it recorded none, or one this release can't read.
    pub automatic_repin: Option<AutomaticRepin>,
}

/// `lastAutomaticRepin`: the release the backend was updated to, and when
/// the CLI pinned it.
#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AutomaticRepin {
    pub to_release: String,
    pub at_ms: u64,
}

/// A Dure release as the CLI records it: `MAJOR.MINOR.PATCH`.
fn release(value: &str) -> bool {
    let parts: Vec<&str> = value.split('.').collect();
    parts.len() == 3
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 9
                && part.bytes().all(|byte| byte.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0'))
        })
}

/// The latest moment the app's webview reads whole: JavaScript's largest
/// safe integer.
const MAX_AT_MS: u64 = (1 << 53) - 1;

/// A link's update, read leniently: a note the app only shows never takes
/// the link with it. A re-pin that found the release it pinned (a restart
/// or a reinstall there) updated nothing, so it says nothing.
fn automatic_repin(value: &Value) -> Option<AutomaticRepin> {
    let note = value.as_object()?;
    let release_of = |name: &str| note.get(name)?.as_str().filter(|value| release(value));
    let to_release = release_of("toRelease")?;
    release_of("fromRelease").filter(|from| *from != to_release)?;
    let at_ms = note
        .get("atMs")?
        .as_u64()
        .filter(|at| (1..=MAX_AT_MS).contains(at))?;
    Some(AutomaticRepin {
        to_release: to_release.to_string(),
        at_ms,
    })
}

impl HostLink {
    /// The update this link records for `generation`, the one its profile
    /// pins now; none for a note an earlier pin left.
    pub fn automatic_repin_of(&self, generation: &str) -> Option<&AutomaticRepin> {
        (self.generation.as_deref() == Some(generation))
            .then_some(self.automatic_repin.as_ref())
            .flatten()
    }
}

/// Profile ID → the app SSH Host it is the backend of. One Host has one
/// profile, and one profile one Host. Read as the CLI's `JSON.parse` reads
/// it: objects only, a number for the version, the last of a repeated key,
/// and any field a later release added to a link.
pub(crate) fn parse_host_links(source: &[u8]) -> Result<Vec<HostLink>, DureBackendTransportError> {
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
    let mut links: Vec<HostLink> = Vec::with_capacity(catalog.len());
    for link in catalog {
        let link = link.as_object().ok_or_else(ssh_references::unavailable)?;
        let field = |name: &str| link.get(name).and_then(Value::as_str);
        let (Some(profile_id), Some(host_id)) = (field("profileId"), field("hostId")) else {
            return Err(ssh_references::unavailable());
        };
        if !valid_profile_id(profile_id)
            || !valid_app_ssh_host_id(host_id)
            || links
                .iter()
                .any(|known| known.profile_id == profile_id || known.host_id == host_id)
        {
            return Err(ssh_references::unavailable());
        }
        links.push(HostLink {
            profile_id: profile_id.to_string(),
            host_id: host_id.to_string(),
            generation: field("generation").map(str::to_string),
            automatic_repin: link.get("lastAutomaticRepin").and_then(automatic_repin),
        });
    }
    Ok(links)
}

/// Every link the catalog under `root` holds; none where it has no
/// `backend-hosts.json`.
pub fn host_links(root: &Path) -> Result<Vec<HostLink>, DureBackendTransportError> {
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
pub fn host_links_or_none(root: &Path) -> (Vec<HostLink>, Option<DureBackendTransportError>) {
    match host_links(root) {
        Ok(links) => (links, None),
        Err(error) => (Vec::new(), Some(error)),
    }
}

/// Whether `profile`'s link is the one [`HOST_LINKS_FILE`] holds: an SSH
/// profile without an SSH record of its own, which would name its Host.
pub fn linked_by_file(profile: &BackendProfile) -> bool {
    profile.ssh.is_none() && matches!(profile.transport, crate::ProfileTransport::Ssh { .. })
}

/// Resolve the links for one selection or the entire desktop listing. The
/// second value says why the file was not read, for the profiles that are
/// [`linked_by_file`].
pub fn profile_links(
    root: &Path,
    profiles: &[BackendProfile],
) -> (Vec<HostLink>, Option<DureBackendTransportError>) {
    let (mut links, unread) = if profiles.iter().any(linked_by_file) {
        host_links_or_none(root)
    } else {
        (Vec::new(), None)
    };
    for profile in profiles {
        let Some(ssh) = &profile.ssh else { continue };
        links.retain(|link| {
            link.profile_id != profile.id && Some(&link.host_id) != ssh.host_id.as_ref()
        });
        if let Some(host_id) = &ssh.host_id {
            links.push(HostLink {
                profile_id: profile.id.clone(),
                host_id: host_id.clone(),
                generation: ssh.generation.clone(),
                automatic_repin: ssh.last_automatic_repin.as_ref().and_then(automatic_repin),
            });
        }
    }
    (links, unread)
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use serde_json::Value;
    use std::os::unix::fs::PermissionsExt as _;

    /// Cases the CLI's `backend-host-links.mjs` is held to as well.
    fn shared() -> Value {
        serde_json::from_str(include_str!("../testdata/backend-hosts.json")).unwrap()
    }

    /// Each link's profile and Host, as the shared cases name them.
    fn pairs(links: Vec<HostLink>) -> Vec<(String, String)> {
        links
            .into_iter()
            .map(|link| (link.profile_id, link.host_id))
            .collect()
    }

    #[test]
    fn shared_link_catalogs_are_read_and_refused_alike() {
        let shared = shared();
        let accepted =
            pairs(parse_host_links(shared["accepted"]["catalog"].to_string().as_bytes()).unwrap());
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
                pairs(parse_host_links(case["source"].as_str().unwrap().as_bytes()).unwrap()),
                expected,
                "{}",
                case["name"]
            );
        }
    }

    fn catalog_with(link: Value) -> Vec<u8> {
        serde_json::json!({ "schemaVersion": 1, "kind": "dure.backend_hosts", "links": [link] })
            .to_string()
            .into_bytes()
    }

    /// The update `dure backend repin --if-updated` followed counts only for
    /// the generation its pin recorded (#1995); a note this release can't
    /// read is left out, and the link stays.
    #[test]
    fn a_link_names_the_update_its_profile_followed_for_the_generation_it_pinned() {
        let link = |note: Value| {
            parse_host_links(&catalog_with(serde_json::json!({
                "profileId": "remote-a",
                "hostId": "ssh-a",
                "generation": "gen-2",
                "instanceId": format!("backend-scope-{}", "a".repeat(48)),
                "release": "0.2.141",
                "lastAutomaticRepin": note,
            })))
            .unwrap()
            .remove(0)
        };
        let followed = link(serde_json::json!({
            "fromRelease": "0.2.140",
            "toRelease": "0.2.141",
            "atMs": 1_765_000_000_000_u64,
        }));
        let note = AutomaticRepin {
            to_release: "0.2.141".into(),
            at_ms: 1_765_000_000_000,
        };
        assert_eq!(followed.automatic_repin_of("gen-2"), Some(&note));
        // A pin since then, by a Dure that records nothing, left it stale.
        assert_eq!(followed.automatic_repin_of("gen-3"), None);
        assert_eq!(
            serde_json::to_value(&note).unwrap(),
            serde_json::json!({ "toRelease": "0.2.141", "atMs": 1_765_000_000_000_u64 })
        );

        let note = |to: &str, at: Value| serde_json::json!({ "fromRelease": "0.2.140", "toRelease": to, "atMs": at });
        for unreadable in [
            serde_json::json!("0.2.141"),
            note("0.2", serde_json::json!(1)),
            note("0.2.141 ", serde_json::json!(1)),
            note("0.02.141", serde_json::json!(1)),
            note("0.2.141", serde_json::json!(-1)),
            note("0.2.141", serde_json::json!(0)),
            // Past what the app's webview reads whole.
            note("0.2.141", serde_json::json!(1_u64 << 53)),
            serde_json::json!({ "fromRelease": "0.2.140", "toRelease": "0.2.141" }),
            // The same release begun again updated nothing.
            serde_json::json!({ "fromRelease": "0.2.141", "toRelease": "0.2.141", "atMs": 1 }),
            serde_json::json!({ "toRelease": "0.2.141", "atMs": 1 }),
        ] {
            let link = link(unreadable.clone());
            assert_eq!(link.profile_id, "remote-a", "{unreadable}");
            assert_eq!(link.automatic_repin_of("gen-2"), None, "{unreadable}");
        }

        // A link with no record names no update for any generation.
        let unrecorded = parse_host_links(&catalog_with(
            serde_json::json!({ "profileId": "remote-a", "hostId": "ssh-a" }),
        ))
        .unwrap()
        .remove(0);
        assert_eq!(unrecorded.generation, None);
        assert_eq!(unrecorded.automatic_repin_of("gen-2"), None);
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
