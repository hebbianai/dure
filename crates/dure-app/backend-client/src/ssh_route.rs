//! Where one connection of an SSH profile goes.
//!
//! A profile dials the address it was saved with, unless `dure profiles add`
//! recorded that it follows an SSH config alias, as the app's own connections
//! to its Host do (`backend-ssh-routes.json`, beside the reference catalog).
//! Such a profile takes its route from Hmux, the one owner of where an alias
//! goes: OpenSSH runs `hmux ssh-route-stdio` as the profile's `ProxyCommand`,
//! which resolves the alias, checks its jump hosts and starts its
//! `ProxyJump` or `ProxyCommand`, exactly as the Host's own connections do.
//! The profile still dials its saved name under `-F /dev/null`, so only its
//! own pinned keys vouch for the server at the end of the route, and nothing
//! else comes from the configuration.
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Read as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt as _};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;

use serde::Deserialize;
use serde_json::{Value, json};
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
/// The Hmux capability of `hmux ssh-route-stdio`.
pub const ROUTE_STDIO_CAPABILITY: &str = "ssh_route_stdio_v1";
/// The longest connect timeout the route command takes.
const MAX_ROUTE_CONNECT_TIMEOUT_MS: u64 = 45_000;
/// Where the route command reports a refusal, in a call's own material folder.
pub const ROUTE_REPORT_FILE: &str = "route-report.json";
/// A report is one small JSON object; its message is bounded at 2 KiB.
const MAX_REPORT_BYTES: u64 = 8 * 1024;
const MAX_FAILURE_WORD_BYTES: usize = 64;
/// `hmux capabilities --json` is a few kilobytes, and answers at once.
const MAX_CAPABILITIES_BYTES: u64 = 256 * 1024;
const CAPABILITIES_TIMEOUT: Duration = Duration::from_millis(2_500);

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

/// What `hmux ssh-route-stdio` is run with for one connection.
pub struct RouteCommand<'a> {
    /// The Hmux executable, a path or a name the shell finds on `PATH`.
    pub hmux: &'a Path,
    pub alias: &'a str,
    /// The address, port and account the profile was saved with.
    pub host: &'a str,
    pub port: u16,
    pub user: &'a str,
    pub connect_timeout_ms: u64,
    /// Where a refusal is reported: a file in the call's own material folder.
    pub report: &'a Path,
}

impl RouteCommand<'_> {
    /// The `ProxyCommand` value that runs it. OpenSSH hands the value to the
    /// person's shell after expanding `%` tokens, so every word is
    /// single-quoted and every `%` doubled: a path with spaces, quotes, `%`,
    /// `$` or non-ASCII characters reaches the command whole. A word with a
    /// control character, an alias, address or account that would read as an
    /// option, and a relative report path are refused instead. The CLI writes
    /// the same value (`testdata/ssh-route-proxy-commands.json`).
    pub fn proxy_command(&self) -> Result<String, DureBackendTransportError> {
        let refused = |reason: &str| {
            DureBackendTransportError::with_details(
                "backend_transport_ssh_route_unresolved",
                "the route this backend profile follows can't be written as a command",
                Some(json!({ "reason": reason })),
            )
        };
        let hmux = self
            .hmux
            .to_str()
            .filter(|hmux| !hmux.is_empty() && quotable(hmux))
            .ok_or_else(|| refused("the Hmux path"))?;
        let report = self
            .report
            .to_str()
            .filter(|report| self.report.is_absolute() && quotable(report))
            .ok_or_else(|| refused("the report path"))?;
        for (word, name) in [
            (self.alias, "the alias"),
            (self.host, "the address"),
            (self.user, "the account"),
        ] {
            if word.is_empty() || word.starts_with('-') || !quotable(word) {
                return Err(refused(name));
            }
        }
        if self.port == 0 {
            return Err(refused("the port"));
        }
        let timeout = self
            .connect_timeout_ms
            .clamp(1, MAX_ROUTE_CONNECT_TIMEOUT_MS);
        Ok(format!(
            "{} ssh-route-stdio --alias {} --host {} --port {} --user {} \
             --connect-timeout-ms {timeout} --report {}",
            shell_word(hmux),
            shell_word(self.alias),
            shell_word(self.host),
            self.port,
            shell_word(self.user),
            shell_word(report),
        )
        .replace('%', "%%"))
    }
}

/// Whether `word` survives the trip to the shell whole. It may hold no
/// control character. OpenSSH also splits an `-o` value into words before it
/// hands `ProxyCommand` its raw text, and there a backslash escapes a quote
/// even inside single quotes: a word that ends in a backslash, or has one
/// before a quote, would leave a quote open, and ssh would refuse the option.
fn quotable(word: &str) -> bool {
    !word.chars().any(char::is_control) && !word.ends_with('\\') && !word.contains("\\'")
}

/// `word` in single quotes, each `'` in it closed, escaped and reopened.
fn shell_word(word: &str) -> String {
    format!("'{}'", word.replace('\'', "'\\''"))
}

/// The route command's refusal at `report`, in the transport's terms, or
/// `None` where it wrote none: the route was carried, or never started. Read
/// once, bounded, owner-only and never through a link. The message, which
/// may name the alias, its addresses and jump hosts, is for the person; the
/// details carry the route's code and the jump host that stopped it, for a
/// caller that words the refusal itself.
pub(crate) fn reported_refusal(report: &Path) -> Option<DureBackendTransportError> {
    let mut file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_NOFOLLOW)
        .open(report)
        .ok()?;
    let metadata = file.metadata().ok()?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
        || metadata.len() > MAX_REPORT_BYTES
    {
        return None;
    }
    let mut source = Vec::new();
    (&mut file)
        .take(MAX_REPORT_BYTES)
        .read_to_end(&mut source)
        .ok()?;
    let report: Value = serde_json::from_slice(&source).ok()?;
    let code = report.get("code")?.as_str()?;
    let message = printable(report.get("message")?.as_str()?);
    if report.get("schemaVersion")?.as_u64()? != 1 {
        return None;
    }
    let mut details = json!({ "routeCode": code });
    if let Some(jump_host) = report.get("jumpHost").and_then(reported_jump_host) {
        details["jumpHost"] = jump_host;
    }
    Some(DureBackendTransportError::with_details(
        refusal_code(code),
        &message,
        Some(details),
    ))
}

/// `text` without control characters, as it is shown and printed.
fn printable(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).collect()
}

/// The jump host a report names, as `{name, failure}`: its name in the
/// person's SSH config, and the word for why the route did not get past it
/// (`JumpHostFailure` in hmux-ssh-transport). A word this client does not know
/// is passed on.
fn reported_jump_host(jump_host: &Value) -> Option<Value> {
    let name = printable(jump_host.get("name")?.as_str()?);
    let failure = jump_host.get("failure")?.as_str()?;
    let is_name = !name.is_empty() && name.len() <= MAX_HOST_WORD_BYTES;
    let is_word = !failure.is_empty()
        && failure.len() <= MAX_FAILURE_WORD_BYTES
        && failure.bytes().all(|byte| byte.is_ascii_alphanumeric());
    (is_name && is_word).then(|| json!({ "name": name, "failure": failure }))
}

/// The transport's code for a route refusal Hmux reported as `code`.
fn refusal_code(code: &str) -> &'static str {
    match code {
        "hmux_ssh_alias_lost" | "hmux_ssh_alias_moved" | "hmux_ssh_alias_rerouted" => {
            "backend_transport_ssh_route_refused"
        }
        "hmux_ssh_jump_host_untrusted" => "backend_transport_jump_host_untrusted",
        "hmux_ssh_route_unavailable" | "hmux_ssh_host_trust_unavailable" => {
            "backend_transport_ssh_route_unresolved"
        }
        _ => "backend_transport_ssh_route_failed",
    }
}

/// A profile that follows an alias, where no Hmux that follows routes was
/// given or found.
fn route_unsupported() -> DureBackendTransportError {
    DureBackendTransportError::new(
        "backend_transport_ssh_route_unsupported",
        "this Dure's Hmux can't follow the SSH config route this backend profile takes; update Dure",
    )
}

/// What the Hmux at a path answered about `ssh-route-stdio`, by the file it
/// was at then: a replaced file is asked again. Only an answer is kept; a
/// question that failed or ran out of time is asked again next time.
static ASKED: Mutex<BTreeMap<PathBuf, (u64, i64, i64, bool)>> = Mutex::new(BTreeMap::new());

/// Requires `hmux` to publish [`ROUTE_STDIO_CAPABILITY`], asking it once per
/// file within its own short limit and `deadline`. A question that runs out
/// of time fails as any request whose time ran out.
pub(crate) async fn require_route_command(
    hmux: Option<&Path>,
    deadline: Instant,
) -> Result<PathBuf, DureBackendTransportError> {
    let hmux = hmux.ok_or_else(route_unsupported)?;
    let stamp = std::fs::metadata(hmux)
        .ok()
        .map(|metadata| (metadata.len(), metadata.mtime(), metadata.mtime_nsec()))
        .ok_or_else(route_unsupported)?;
    let known = ASKED
        .lock()
        .ok()
        .and_then(|asked| asked.get(hmux).copied())
        .filter(|&(len, mtime, nsec, _)| (len, mtime, nsec) == stamp)
        .map(|(.., supported)| supported);
    let supported = match known {
        Some(supported) => supported,
        None => match publishes_route_command(hmux, deadline).await {
            Asked::Answered(supported) => {
                if let Ok(mut asked) = ASKED.lock() {
                    asked.insert(hmux.to_path_buf(), (stamp.0, stamp.1, stamp.2, supported));
                }
                supported
            }
            Asked::Unanswered => false,
            Asked::TimedOut => {
                return Err(DureBackendTransportError::new(
                    "backend_transport_timeout",
                    "the backend connection exceeded its deadline",
                ));
            }
        },
    };
    supported
        .then(|| hmux.to_path_buf())
        .ok_or_else(route_unsupported)
}

/// How asking an Hmux what it publishes went.
enum Asked {
    /// It said whether it publishes the route command.
    Answered(bool),
    /// It could not be run, failed, or said nothing readable.
    Unanswered,
    TimedOut,
}

async fn publishes_route_command(hmux: &Path, deadline: Instant) -> Asked {
    let Ok(mut child) = Command::new(hmux)
        .args(["capabilities", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
    else {
        return Asked::Unanswered;
    };
    let Some(mut stdout) = child.stdout.take() else {
        return Asked::Unanswered;
    };
    let answered = async {
        let mut answer = Vec::new();
        (&mut stdout)
            .take(MAX_CAPABILITIES_BYTES)
            .read_to_end(&mut answer)
            .await
            .ok()?;
        child.wait().await.ok()?.success().then_some(answer)
    };
    let limit = deadline.min(Instant::now() + CAPABILITIES_TIMEOUT);
    let Ok(answer) = timeout_at(limit, answered).await else {
        return Asked::TimedOut;
    };
    let capabilities = answer
        .and_then(|answer| serde_json::from_slice::<Value>(&answer).ok())
        .and_then(|manifest| manifest.get("capabilities")?.as_array().cloned());
    match capabilities {
        Some(capabilities) => Asked::Answered(
            capabilities
                .iter()
                .any(|capability| capability.as_str() == Some(ROUTE_STDIO_CAPABILITY)),
        ),
        None => Asked::Unanswered,
    }
}

/// The `ProxyCommand` one connection of `selected` runs, where its profile
/// follows an SSH config alias, with its refusal reported at `report`.
pub(crate) async fn proxy_command_for(
    selected: &SelectedProfile,
    hmux: Option<&Path>,
    report: &Path,
    deadline: Instant,
) -> Result<Option<String>, DureBackendTransportError> {
    let Some(alias) = selected
        .ssh_references
        .as_ref()
        .and_then(|references| references.ssh_config_alias.as_deref())
    else {
        return Ok(None);
    };
    let ProfileTransport::Ssh {
        host, port, user, ..
    } = &selected.profile.transport
    else {
        return Ok(None);
    };
    let hmux = require_route_command(hmux, deadline).await?;
    RouteCommand {
        hmux: &hmux,
        alias,
        host,
        port: *port,
        user,
        connect_timeout_ms: effective_connect_timeout_ms(&selected.profile),
        report,
    }
    .proxy_command()
    .map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    /// Cases the CLI's `backend-ssh-routes.mjs` is held to as well.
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
    fn shared_known_hosts_names_match() {
        for case in shared()["knownHostsNames"].as_array().unwrap() {
            let port = u16::try_from(case["port"].as_u64().unwrap()).unwrap();
            assert_eq!(
                profile_known_hosts_name(case["host"].as_str().unwrap(), port),
                case["name"].as_str().unwrap()
            );
        }
    }

    fn proxy_vectors() -> Value {
        serde_json::from_str(include_str!("../testdata/ssh-route-proxy-commands.json")).unwrap()
    }

    fn route_command(case: &Value) -> (PathBuf, PathBuf, RouteCommandCase) {
        (
            PathBuf::from(case["hmux"].as_str().unwrap()),
            PathBuf::from(case["report"].as_str().unwrap()),
            RouteCommandCase {
                alias: case["alias"].as_str().unwrap().to_string(),
                host: case["host"].as_str().unwrap().to_string(),
                port: u16::try_from(case["port"].as_u64().unwrap()).unwrap(),
                user: case["user"].as_str().unwrap().to_string(),
                connect_timeout_ms: case["connectTimeoutMs"].as_u64().unwrap(),
            },
        )
    }

    struct RouteCommandCase {
        alias: String,
        host: String,
        port: u16,
        user: String,
        connect_timeout_ms: u64,
    }

    fn proxy_command_of(case: &Value) -> Result<String, DureBackendTransportError> {
        let (hmux, report, words) = route_command(case);
        RouteCommand {
            hmux: &hmux,
            alias: &words.alias,
            host: &words.host,
            port: words.port,
            user: &words.user,
            connect_timeout_ms: words.connect_timeout_ms,
            report: &report,
        }
        .proxy_command()
    }

    #[test]
    fn shared_route_commands_are_written_and_refused_alike() {
        let vectors = proxy_vectors();
        for case in vectors["commands"].as_array().unwrap() {
            assert_eq!(
                proxy_command_of(case).unwrap(),
                case["proxyCommand"].as_str().unwrap(),
                "{}",
                case["name"]
            );
        }
        for case in vectors["refused"].as_array().unwrap() {
            let error = proxy_command_of(case).unwrap_err();
            assert_eq!(
                error.code, "backend_transport_ssh_route_unresolved",
                "{}",
                case["name"]
            );
        }
    }

    #[test]
    fn shared_report_codes_read_alike() {
        let vectors = proxy_vectors();
        for (code, expected) in vectors["reportCodes"].as_object().unwrap() {
            assert_eq!(refusal_code(code), expected.as_str().unwrap(), "{code}");
        }
    }

    #[test]
    fn shared_reported_jump_hosts_are_read_alike() {
        for case in proxy_vectors()["reportedJumpHosts"].as_array().unwrap() {
            let directory = tempfile::tempdir().unwrap();
            let mut report = json!({
                "schemaVersion": 1,
                "code": "hmux_ssh_jump_host_failed",
                "message": "the jump host\u{1b}[31m did not answer",
            });
            if let Some(jump_host) = case.get("jumpHost") {
                report["jumpHost"] = jump_host.clone();
            }
            let path = write_report(directory.path(), 0o600, &report.to_string());
            let refusal = reported_refusal(&path).unwrap();
            assert_eq!(refusal.message, "the jump host[31m did not answer");
            let details = refusal.details.unwrap();
            let read = details.get("jumpHost").cloned().unwrap_or_default();
            assert_eq!(read, case["read"], "{}", case["name"]);
        }
    }

    fn write_report(directory: &Path, mode: u32, source: &str) -> PathBuf {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let path = directory.join(ROUTE_REPORT_FILE);
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&path)
            .unwrap();
        file.write_all(source.as_bytes()).unwrap();
        path
    }

    #[test]
    fn a_report_is_read_as_the_transports_refusal_with_the_route_code_alone_in_details() {
        let directory = tempfile::tempdir().unwrap();
        let path = write_report(
            directory.path(),
            0o600,
            r#"{"schemaVersion":1,"code":"hmux_ssh_jump_host_untrusted","message":"the jump host bastion has no enrolled known_hosts key"}"#,
        );
        let refusal = reported_refusal(&path).unwrap();
        assert_eq!(refusal.code, "backend_transport_jump_host_untrusted");
        assert!(refusal.message.contains("bastion"));
        assert_eq!(
            refusal.details,
            Some(json!({ "routeCode": "hmux_ssh_jump_host_untrusted" }))
        );
    }

    #[test]
    fn a_report_that_is_not_owner_only_a_link_or_unbounded_is_not_read() {
        let directory = tempfile::tempdir().unwrap();
        let report = r#"{"schemaVersion":1,"code":"hmux_ssh_alias_lost","message":"lost"}"#;
        let open = write_report(directory.path(), 0o644, report);
        assert!(reported_refusal(&open).is_none());
        let other = tempfile::tempdir().unwrap();
        let target = write_report(other.path(), 0o600, report);
        let link = directory.path().join("link.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(reported_refusal(&link).is_none());
        let third = tempfile::tempdir().unwrap();
        let long = format!(
            r#"{{"schemaVersion":1,"code":"hmux_ssh_alias_lost","message":"{}"}}"#,
            "x".repeat(usize::try_from(MAX_REPORT_BYTES).unwrap())
        );
        let unbounded = write_report(third.path(), 0o600, &long);
        assert!(reported_refusal(&unbounded).is_none());
        assert!(reported_refusal(&directory.path().join("missing.json")).is_none());
    }

    /// Writes a stand-in `hmux` through a short-lived writer process. A child
    /// that another test thread forks meanwhile would otherwise inherit this
    /// process's writable descriptor, and Linux refuses to run a file that is
    /// open for writing (`ETXTBSY`).
    fn write_stand_in(path: &Path, script: &str) {
        let status = std::process::Command::new("/bin/sh")
            .args([
                "-c",
                r#"printf '%s' "$1" > "$2" && chmod 700 "$2""#,
                "writer",
            ])
            .arg(script)
            .arg(path)
            .status()
            .unwrap();
        assert!(status.success(), "write the hmux stand-in: {status}");
    }

    #[tokio::test]
    async fn an_hmux_without_the_route_command_is_refused_and_asked_once_per_file() {
        let directory = tempfile::tempdir().unwrap();
        let hmux = directory.path().join("hmux");
        let asked = directory.path().join("asked");
        let write = |capabilities: &str| {
            write_stand_in(
                &hmux,
                &format!(
                    "#!/bin/sh\necho asked >> '{}'\nprintf '%s' '{{\"schemaVersion\":2,\"capabilities\":[{capabilities}]}}'\n",
                    asked.display()
                ),
            );
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        write(r#""pairing_v1""#);
        let error = require_route_command(Some(&hmux), deadline)
            .await
            .unwrap_err();
        assert_eq!(error.code, "backend_transport_ssh_route_unsupported");
        assert!(require_route_command(Some(&hmux), deadline).await.is_err());
        assert_eq!(std::fs::read_to_string(&asked).unwrap().lines().count(), 1);
        // A replaced Hmux is asked again.
        write(r#""pairing_v1","ssh_route_stdio_v1""#);
        assert_eq!(
            require_route_command(Some(&hmux), deadline).await.unwrap(),
            hmux
        );
        let error = require_route_command(None, deadline).await.unwrap_err();
        assert_eq!(error.code, "backend_transport_ssh_route_unsupported");
    }

    #[tokio::test]
    async fn an_hmux_that_fails_or_is_slow_to_answer_is_asked_again() {
        let directory = tempfile::tempdir().unwrap();
        let hmux = directory.path().join("hmux");
        let asked = directory.path().join("asked");
        write_stand_in(
            &hmux,
            &format!(
                "#!/bin/sh\necho asked >> '{}'\nexec sleep 5\n",
                asked.display()
            ),
        );
        let soon = Instant::now() + Duration::from_millis(300);
        let error = require_route_command(Some(&hmux), soon).await.unwrap_err();
        assert_eq!(error.code, "backend_transport_timeout");
        let soon = Instant::now() + Duration::from_millis(300);
        assert!(require_route_command(Some(&hmux), soon).await.is_err());
        assert_eq!(std::fs::read_to_string(&asked).unwrap().lines().count(), 2);
    }
}
