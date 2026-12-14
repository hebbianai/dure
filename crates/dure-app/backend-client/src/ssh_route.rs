//! Where one connection of an SSH profile goes.
//!
//! A profile dials the address it was saved with, unless `dure profiles add`
//! recorded that it follows an SSH config alias, as the app's own connections
//! to its Host do (`backend-ssh-routes.json`, beside the reference catalog).
//! Such a profile dials the `HostName` and `Port` that `ssh -G <alias>` gives
//! now, and takes nothing else from the configuration: it still logs in as its
//! saved user under `-F /dev/null`, and only its own pinned keys vouch for the
//! server, looked up under the saved name through `HostKeyAlias`.
use std::path::Path;
use std::process::Stdio;

use serde::Deserialize;
use serde_json::json;
use tokio::io::AsyncReadExt as _;
use tokio::process::Command;
use tokio::time::{Duration, Instant, timeout_at};

use crate::{
    DureBackendTransportError, ProfileTransport, SelectedProfile, effective_connect_timeout_ms,
    ssh_references, valid_profile_id,
};

pub const ROUTES_FILE: &str = "backend-ssh-routes.json";
const MAX_ROUTES: usize = 64;
/// The longest host word `ssh` is handed, as hmux-ssh-transport bounds an alias.
const MAX_HOST_WORD_BYTES: usize = 512;
const HOST_SHELL_CHARACTERS: &str = "'`\"$\\;&<>|(){}";
/// An `ssh -G` answer is a few kilobytes.
const MAX_ANSWER_BYTES: u64 = 256 * 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Catalog {
    schema_version: u16,
    kind: String,
    routes: Vec<Route>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Route {
    profile_id: String,
    ssh_config_alias: String,
}

/// Where a connection goes, and the name its pinned keys are filed under
/// when that is not its own address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshDestination {
    pub host: String,
    pub port: u16,
    pub user: String,
    pub host_key_alias: Option<String>,
}

/// What `ssh` takes as one host name: a bounded word that is not an option,
/// with no white space, control character, or character that a shell or
/// OpenSSH would act on (as hmux-ssh-transport's alias check has it).
/// U+FFFD stands for bytes that were not UTF-8.
pub fn is_ssh_host_word(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_HOST_WORD_BYTES
        && !value.starts_with('-')
        && !value.chars().any(|c| {
            c.is_whitespace()
                || c.is_control()
                || c == char::REPLACEMENT_CHARACTER
                || HOST_SHELL_CHARACTERS.contains(c)
        })
}

/// The known_hosts name a profile's pinned keys are filed under: the address
/// it was saved with, bracketed with its port unless that is 22.
pub fn profile_known_hosts_name(host: &str, port: u16) -> String {
    let name = host.to_lowercase();
    if port == 22 {
        name
    } else {
        format!("[{name}]:{port}")
    }
}

fn unavailable() -> DureBackendTransportError {
    ssh_references::unavailable()
}

/// Profile ID → the alias it follows.
pub(crate) fn parse_routes(
    source: &[u8],
) -> Result<Vec<(String, String)>, DureBackendTransportError> {
    let catalog: Catalog = serde_json::from_slice(source).map_err(|_| unavailable())?;
    if catalog.schema_version != 1
        || catalog.kind != "dure.backend_ssh_routes"
        || catalog.routes.len() > MAX_ROUTES
    {
        return Err(unavailable());
    }
    let mut routes: Vec<(String, String)> = Vec::with_capacity(catalog.routes.len());
    for route in catalog.routes {
        if !valid_profile_id(&route.profile_id)
            || !is_ssh_host_word(&route.ssh_config_alias)
            || routes.iter().any(|(id, _)| *id == route.profile_id)
        {
            return Err(unavailable());
        }
        routes.push((route.profile_id, route.ssh_config_alias));
    }
    Ok(routes)
}

/// The alias profile `profile_id` follows, or `None` for one that dials its
/// saved address.
pub(crate) fn followed_alias(
    root: &Path,
    profile_id: &str,
) -> Result<Option<String>, DureBackendTransportError> {
    let Some(source) = ssh_references::read_catalog(&root.join(ROUTES_FILE))? else {
        return Ok(None);
    };
    Ok(parse_routes(&source)?
        .into_iter()
        .find_map(|(id, alias)| (id == profile_id).then_some(alias)))
}

/// The `hostname` and `port` lines of an `ssh -G` answer. Another line may
/// hold bytes that are not UTF-8, such as a `SetEnv` value; only these two
/// lines must be readable.
pub fn address_of_answer(answer: &[u8]) -> Option<(String, u16)> {
    address_of(&String::from_utf8_lossy(answer))
}

fn address_of(answer: &str) -> Option<(String, u16)> {
    let mut host = None;
    let mut port = None;
    for line in answer.lines() {
        let mut words = line.trim().split(' ');
        let (Some(key), Some(value), None) = (words.next(), words.next(), words.next()) else {
            continue;
        };
        match key {
            "hostname" => host = Some(value.to_string()),
            "port" => {
                let digits = value.bytes().all(|byte| byte.is_ascii_digit());
                port = value
                    .parse::<u16>()
                    .ok()
                    .filter(|_| digits && !value.starts_with('0'));
            }
            _ => {}
        }
    }
    Some((host.filter(|host| is_ssh_host_word(host))?, port?))
}

/// Where a profile goes when it follows no alias: the address it was saved with.
pub fn saved_destination(selected: &SelectedProfile) -> Option<SshDestination> {
    let ProfileTransport::Ssh {
        host, port, user, ..
    } = &selected.profile.transport
    else {
        return None;
    };
    Some(SshDestination {
        host: host.clone(),
        port: *port,
        user: user.clone(),
        host_key_alias: None,
    })
}

/// Where one connection of `selected` goes now. The alias is looked up with
/// the person's own SSH configuration, by the same `ssh` that will connect,
/// within the profile's connect timeout.
pub async fn resolve_destination(
    selected: &SelectedProfile,
    ssh_command: &Path,
    deadline: Instant,
) -> Result<SshDestination, DureBackendTransportError> {
    let saved = saved_destination(selected).ok_or_else(|| {
        DureBackendTransportError::new(
            "backend_transport_endpoint_unsupported",
            "the selected backend endpoint is unsupported",
        )
    })?;
    let Some(alias) = selected
        .ssh_references
        .as_ref()
        .and_then(|references| references.ssh_config_alias.as_deref())
    else {
        return Ok(saved);
    };
    let limit =
        Instant::now() + Duration::from_millis(effective_connect_timeout_ms(&selected.profile));
    let (host, port) = look_up(ssh_command, alias, deadline.min(limit))
        .await
        .map_err(|failure| match failure {
            // As any request whose time ran out.
            LookUpFailure::Timeout => DureBackendTransportError::new(
                "backend_transport_timeout",
                "the backend connection exceeded its deadline",
            ),
            LookUpFailure::Unresolved(reason) => DureBackendTransportError::with_details(
                "backend_transport_ssh_route_unresolved",
                "the SSH config alias this backend profile follows names no host to connect to",
                Some(json!({ "alias": alias, "reason": reason })),
            ),
        })?;
    Ok(SshDestination {
        host,
        port,
        host_key_alias: Some(profile_known_hosts_name(&saved.host, saved.port)),
        user: saved.user,
    })
}

enum LookUpFailure {
    Timeout,
    Unresolved(&'static str),
}

impl From<&'static str> for LookUpFailure {
    fn from(reason: &'static str) -> Self {
        Self::Unresolved(reason)
    }
}

async fn look_up(
    ssh_command: &Path,
    alias: &str,
    deadline: Instant,
) -> Result<(String, u16), LookUpFailure> {
    if !is_ssh_host_word(alias) {
        return Err("it is not one SSH host name".into());
    }
    let mut child = Command::new(ssh_command)
        .args(["-G", "--", alias])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .map_err(|_| "`ssh -G` could not run")?;
    let mut stdout = child.stdout.take().ok_or("`ssh -G` could not run")?;
    let answered = async {
        let mut answer = Vec::new();
        (&mut stdout)
            .take(MAX_ANSWER_BYTES)
            .read_to_end(&mut answer)
            .await
            .map_err(|_| "`ssh -G` failed")?;
        let status = child.wait().await.map_err(|_| "`ssh -G` failed")?;
        if !status.success() {
            return Err("`ssh -G` failed");
        }
        Ok(answer)
    };
    let answer = timeout_at(deadline, answered)
        .await
        .map_err(|_| LookUpFailure::Timeout)??;
    address_of_answer(&answer).ok_or_else(|| "`ssh -G` named no host and port".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Cases the CLI's `backend-ssh-routes.mjs` and `ssh-config-address.mjs`
    /// are held to as well.
    fn shared() -> Value {
        serde_json::from_str(include_str!("../testdata/ssh-routes.json")).unwrap()
    }

    #[test]
    fn shared_route_catalogs_are_read_and_refused_alike() {
        let shared = shared();
        let accepted = parse_routes(shared["accepted"].to_string().as_bytes()).unwrap();
        assert_eq!(
            accepted,
            [
                ("remote-a".to_string(), "build-box".to_string()),
                ("remote-b".to_string(), "build.example.test".to_string()),
            ]
        );
        for case in shared["refused"].as_array().unwrap() {
            let error = parse_routes(case["catalog"].to_string().as_bytes()).unwrap_err();
            assert_eq!(
                error.code, "backend_transport_reference_unavailable",
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn shared_ssh_answers_give_the_same_address() {
        for case in shared()["answers"].as_array().unwrap() {
            let address = address_of(case["answer"].as_str().unwrap());
            let expected = case["address"].as_object().map(|address| {
                (
                    address["host"].as_str().unwrap().to_string(),
                    u16::try_from(address["port"].as_u64().unwrap()).unwrap(),
                )
            });
            assert_eq!(address, expected, "{}", case["name"]);
        }
    }

    #[test]
    fn bytes_that_are_not_utf8_matter_only_in_the_address_lines() {
        let mut answer = b"setenv GREETING=caf".to_vec();
        answer.extend([0xe9, b'\n']);
        answer.extend(b"hostname 100.64.0.5\nport 2201\n");
        assert_eq!(
            address_of_answer(&answer),
            Some(("100.64.0.5".to_string(), 2201))
        );
        let mut host = b"hostname caf".to_vec();
        host.extend([0xe9]);
        host.extend(b".example.test\nport 22\n");
        assert_eq!(address_of_answer(&host), None);
    }

    #[test]
    fn shared_known_hosts_names_match() {
        for case in shared()["knownHostsNames"].as_array().unwrap() {
            let port = u16::try_from(case["port"].as_u64().unwrap()).unwrap();
            assert_eq!(
                profile_known_hosts_name(case["host"].as_str().unwrap(), port),
                case["name"].as_str().unwrap()
            );
        }
    }
}
