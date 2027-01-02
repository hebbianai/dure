//! Private details in a first cloud prompt. Only Finding crosses the check:
//! never a substring, a byte position, or even the size of a match.
use std::collections::{HashSet, VecDeque};
use std::net::IpAddr;
use std::path::Path;
use std::process::Stdio;
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use dure_app::ProviderCredentialProfileStore as _;
use serde::Serialize;
use serde_json::json;
use tokio::io::AsyncWriteExt as _;

use crate::{BackendDispatchError, ServiceState};

pub(crate) use dure_backend_client::CLOUD_TASK_PRIVATE_CAPABILITY as CAPABILITY;
pub(crate) const CODE: &str = "cloud_task_private";
const LIMIT: Duration = Duration::from_secs(6);
const MAX: usize = 20;
const MIN_NAME: usize = 6;
/// How long a start may take from the question about its place to its launch.
const CLEAN_FOR: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Kind {
    HomePath,
    Email,
    Login,
    PrivateHost,
    Key,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub(crate) struct Finding {
    kind: Kind,
    line: usize,
}

#[derive(Default)]
struct Facts {
    home: Option<String>,
    host: Option<String>,
    logins: HashSet<String>,
}

impl Facts {
    fn add_login(&mut self, provider: &str, id: &str, name: &str) {
        if !id.is_empty() {
            self.logins.insert(id.to_owned());
        }
        if name.chars().count() >= MIN_NAME
            && !name.eq_ignore_ascii_case(provider)
            && !name.eq_ignore_ascii_case(dure_app::provider_display_name(provider))
        {
            self.logins.insert(name.to_owned());
        }
    }

    async fn read(
        store: &crate::SqliteDomainStore,
        providers: &dure_app::AgentProviderRegistry,
    ) -> Self {
        let mut facts = Self {
            home: std::env::home_dir().and_then(|p| p.into_os_string().into_string().ok()),
            host: computer_name(),
            ..Self::default()
        };
        for provider in providers.provider_ids() {
            let Ok(profiles) = store.provider_credential_profiles(provider).await else {
                continue;
            };
            if profiles.is_empty() {
                continue;
            }
            let names = store
                .provider_account_names(provider)
                .await
                .unwrap_or_default();
            for profile in profiles {
                let name = dure_app::provider_account_label(
                    &names,
                    &profile.reference_id,
                    Some(&profile.credential_generation),
                );
                facts.add_login(provider.as_str(), &profile.reference_id, name);
            }
        }
        facts
    }
}

#[cfg(unix)]
fn computer_name() -> Option<String> {
    let mut bytes = [0u8; 256];
    // SAFETY: gethostname receives a writable buffer of the specified size.
    if unsafe { libc::gethostname(bytes.as_mut_ptr().cast(), bytes.len()) } != 0 {
        return None;
    }
    let end = bytes.iter().position(|&b| b == 0)?;
    std::str::from_utf8(&bytes[..end]).ok().map(str::to_owned)
}

#[cfg(windows)]
fn computer_name() -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetComputerNameW(buffer: *mut u16, size: *mut u32) -> i32;
    }
    let mut name = [0u16; 256];
    let mut size = name.len() as u32;
    // SAFETY: size is the writable capacity in UTF-16 units, then the length.
    if unsafe { GetComputerNameW(name.as_mut_ptr(), &mut size) } == 0 {
        return None;
    }
    String::from_utf16(&name[..size as usize]).ok()
}

fn hangul(c: char) -> bool {
    matches!(c,'가'..='힣'|'ㄱ'..='ㅣ')
}

// An attached Korean particle is outside a Latin name or a path.
fn word(c: char) -> bool {
    c == '_' || (c.is_alphanumeric() && !hangul(c))
}

fn named<'a>(line: &'a str, name: &str, mut found: impl FnMut(&'a str)) {
    if name.is_empty() {
        return;
    }
    for (at, _) in line.char_indices() {
        if line[..at].ends_with(word) {
            continue;
        }
        if let Some(value) = line[at..].get(..name.len())
            && value.eq_ignore_ascii_case(name)
            && !line[at + name.len()..].starts_with(word)
        {
            found(value);
        }
    }
}

fn path_end(c: char) -> bool {
    c.is_whitespace()
        || matches!(
            c,
            '"' | '\''
                | '\x60'
                | '<'
                | '>'
                | '('
                | ')'
                | '['
                | ']'
                | '{'
                | '}'
                | ','
                | ';'
                | ':'
                | '?'
                | '!'
                | '。'
                | '，'
        )
}

// What a relative path can go through. Chinese or Japanese text can stand
// directly before a path, and so can a written-out line end.
fn folder(name: &str) -> bool {
    matches!(name, "." | ".." | "~")
        || name.ends_with(|c| word(c) && c < '\u{250}')
            && name.contains(char::is_alphanumeric)
            && !["\\n", "\\r", "\\t"].iter().any(|end| name.ends_with(end))
}

// A home folder begins a path. Inside one, `home` and `Users` are ordinary folder names.
// What isn't plainly such a folder leaves the home folder found.
fn inside_path(before: &str) -> bool {
    let token = before
        .rsplit(|c| (c != ':' && path_end(c)) || c == '=')
        .next()
        .unwrap_or_default();
    let mut parent = token.rsplit(':').next().unwrap_or_default();
    if !folder(parent.rsplit('/').next().unwrap_or_default())
        && !(parent.ends_with('*') && parent.contains('/'))
    {
        return false;
    }
    if let Some((scheme, _)) = token.rsplit_once("://") {
        return scheme.ends_with("http") || scheme.ends_with("https");
    }
    // An option, a variable, a diff's sign or text directly before the path: -I/Users/…, $ROOT/home/…
    let first = parent.split('/').next().unwrap_or_default();
    if first.starts_with(['-', '$', '+']) || !folder(first) {
        let rest = &parent[first.len()..];
        if rest.is_empty() && !first.starts_with('+') {
            return false;
        }
        parent = rest;
    }
    // Windows names its Linux systems and other computers after two slashes.
    if parent.starts_with("//") {
        return false;
    }
    let root = parent.strip_prefix('/').unwrap_or(parent).split('/').next();
    let port = parent != token
        && root.is_some_and(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()));
    // A drive in Git Bash and Cygwin: /c/Users/…, /cygdrive/c/Users/…
    let drive = parent
        .strip_prefix("/cygdrive/")
        .or(parent.strip_prefix('/'))
        .is_some_and(|d| d.len() == 1 && d.bytes().all(|b| b.is_ascii_alphabetic()));
    // Where systems, mounts and containers keep home folders.
    let mounted = parent.starts_with('/')
        && matches!(
            root,
            Some("mnt" | "Volumes" | "host" | "rootfs" | "media" | "net" | "nfs" | "srv" | "data")
        );
    !port
        && !drive
        && !mounted
        && !matches!(parent, "/var" | "/usr" | "/export" | "/System/Volumes/Data")
}

// How much of `rest` is this computer's own home. Git Bash, Cygwin and WSL write its drive in their own way.
fn own_home(rest: &str, home: &str) -> Option<usize> {
    let whole = |len: usize| {
        let tail = rest.get(len..)?;
        (tail.is_empty()
            || tail.starts_with(['/', '\\', '.'])
            || tail.starts_with(path_end)
            || tail.starts_with(hangul))
        .then_some(len)
    };
    if home.len() < 2 {
        return None;
    }
    if rest.starts_with(home) {
        return whole(home.len());
    }
    let (drive, path) = home.split_once(':').filter(|(drive, _)| drive.len() == 1)?;
    [("", ":"), ("/", ""), ("/cygdrive/", ""), ("/mnt/", "")]
        .iter()
        .find_map(|(before, after)| {
            let tail = rest.strip_prefix(before)?;
            if !tail.get(..1)?.eq_ignore_ascii_case(drive) {
                return None;
            }
            let said = tail[1..].strip_prefix(after)?.get(..path.len())?;
            let same = said.bytes().zip(path.bytes()).all(|(a, b)| {
                a.eq_ignore_ascii_case(&b) || matches!((a, b), (b'/' | b'\\', b'/' | b'\\'))
            });
            same.then(|| whole(before.len() + 1 + after.len() + path.len()))
                .flatten()
        })
}

// Only known settings pages or an explicitly named settings route can stand for an unknown home.
fn home_route(before: &str, value: &str, after: &str) -> bool {
    match value {
        "/home/settings/profile" | "/home/settings/account" | "/home/settings/security" => true,
        "/home/settings" => {
            let separator = |c: char| !word(c);
            before
                .trim_end_matches(separator)
                .rsplit(separator)
                .next()
                .is_some_and(|s| s.eq_ignore_ascii_case("route"))
                || after
                    .trim_start_matches(separator)
                    .split(separator)
                    .next()
                    .is_some_and(|s| s.eq_ignore_ascii_case("route"))
        }
        _ => false,
    }
}

fn homes<'a>(line: &'a str, home: Option<&str>, mut found: impl FnMut(&'a str)) {
    let mut drive_slash = None;
    let mut end = 0;
    for (at, c) in line.char_indices() {
        if at < end {
            continue;
        }
        let rest = &line[at..];
        let before = &line[..at];
        // "path:/Users/…" names no drive.
        let drive = c.is_ascii_alphabetic()
            && rest.as_bytes().get(1) == Some(&b':')
            && (rest.as_bytes().get(2) == Some(&b'\\') || !before.ends_with(word));
        let own = home.and_then(|h| own_home(rest, h));
        if !drive && !rest.starts_with("/Users/") && !rest.starts_with("/home/") && own.is_none() {
            continue;
        }
        let prefix = if drive
            && rest.get(2..9).is_some_and(|s| {
                s.eq_ignore_ascii_case("\\Users\\") || s.eq_ignore_ascii_case("/Users/")
            }) {
            drive_slash = Some(at + 2);
            9
        } else if rest.starts_with("/Users/") && drive_slash != Some(at) {
            7
        } else if rest.starts_with("/home/") {
            6
        } else if let Some(len) = own {
            len
        } else {
            continue;
        };
        let boundary = before.is_empty() || before.ends_with(path_end) || before.ends_with('=');
        if own.is_none() && !drive && inside_path(before) {
            continue;
        }
        let tail = &rest[prefix..];
        // A known home can contain spaces. So can an account folder on Windows.
        let from = if let Some(len) = own {
            len
        } else if drive
            && let Some(slash) = tail.find(['\\', '/'])
            && tail[..slash].chars().all(|c| c == ' ' || !path_end(c))
        {
            prefix + slash
        } else {
            prefix
        };
        let raw = rest[..from + rest[from..].find(path_end).unwrap_or(rest.len() - from)]
            .trim_end_matches('.');
        let latin = raw.trim_end_matches(hangul);
        let value = if latin.len() >= from && !latin.ends_with(['/', '\\']) {
            latin
        } else {
            raw
        };
        let user = value
            .get(prefix..)
            .unwrap_or_default()
            .split(['/', '\\'])
            .next()
            .unwrap_or_default();
        if own.is_none()
            // "/Users/…", "/home/*" and "/Users/$USER" name nobody.
            && ((boundary && home_route(before, value, &rest[value.len()..]))
                || !user.contains(char::is_alphanumeric)
                || user.starts_with(['$', '%'])
                || matches!(
                    user.to_ascii_lowercase().as_str(),
                    "you" | "user" | "username" | "name" | "me" | "runner" | "shared" | "public"
                ))
        {
            continue;
        }
        end = at + value.len();
        found(value);
    }
}

fn version(domain: &str) -> bool {
    let version = domain.strip_prefix(['v', 'V']).unwrap_or(domain);
    // Keep domains such as v2.3.4-studio.net even when the first labels look like a release.
    if version
        .rsplit_once('.')
        .is_some_and(|(_, last)| last.len() > 1 && last.bytes().all(|b| b.is_ascii_alphabetic()))
    {
        return false;
    }
    let core = version.split_once('-').map_or(version, |(core, _)| core);
    matches!(core.matches('.').count(), 1 | 2)
        && core.split('.').enumerate().all(|(at, part)| {
            !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit())
                || at > 0 && part.eq_ignore_ascii_case("x")
        })
}

fn emails<'a>(line: &'a str, mut found: impl FnMut(&'a str)) {
    for (at, _) in line.match_indices('@') {
        let (before, after) = (&line[..at], &line[at + 1..]);
        let local = before
            .rsplit(|c: char| !c.is_ascii_alphanumeric() && !".!#$%&'*+/=?^_{}|~-".contains(c))
            .next()
            .unwrap_or_default()
            .trim_start_matches(['\'', '.']);
        let domain = after
            .split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '.' | '-'))
            .next()
            .unwrap_or_default()
            .trim_end_matches('.');
        if local.is_empty()
            || !domain.contains('.')
            || domain.split('.').any(str::is_empty)
            || version(domain)
            || before
                .strip_suffix("ssh://git")
                .is_some_and(|s| !s.ends_with(word))
            || (local == "git" && after[domain.len()..].starts_with(':'))
        {
            continue;
        }
        let lower = domain.to_ascii_lowercase();
        if [
            "example.com",
            "example.net",
            "example.org",
            "example",
            "invalid",
            "localhost",
            "test",
        ]
        .iter()
        .any(|d| lower == *d || lower.strip_suffix(d).is_some_and(|s| s.ends_with('.')))
        {
            continue;
        }
        let value = &line[at - local.len()..at + 1 + domain.len()];
        if dure_source_control::addresses::is_personal(value) {
            found(value);
        }
    }
}

fn private_ip(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            ip.is_private() || ip.is_link_local() || matches!(ip.octets(), [100, 64..=127, _, _])
        }
        IpAddr::V6(ip) => {
            ip.is_unique_local()
                || ip.is_unicast_link_local()
                || ip
                    .to_ipv4_mapped()
                    .is_some_and(|v4| private_ip(IpAddr::V4(v4)))
        }
    }
}

fn hosts<'a>(line: &'a str, host: Option<&str>, mut found: impl FnMut(&'a str)) {
    let short = host
        .and_then(|h| h.split_once('.'))
        .map(|(name, _)| name)
        .filter(|name| name.chars().count() >= MIN_NAME);
    for name in [host, short]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_ascii())
    {
        named(line, name, &mut found);
    }
    for field in line.split(|c: char| !c.is_ascii_hexdigit() && !matches!(c, ':' | '.')) {
        if field.contains("::") || field.matches(':').count() >= 2 {
            let addr = field.trim_end_matches('.');
            if addr.parse().is_ok_and(private_ip) {
                found(addr);
            }
        }
    }
    for field in line.split(|c: char| !c.is_ascii_alphanumeric() && !matches!(c, '-' | '_' | '.')) {
        let addr = field.trim_matches('.');
        if addr.is_empty() || addr.eq_ignore_ascii_case("localhost") {
            continue;
        }
        if addr.parse().is_ok_and(private_ip) {
            found(addr);
            continue;
        }
        // A file name such as .env.local, but not the domain *.garden.internal.
        let before = &line[..field.as_ptr() as usize - line.as_ptr() as usize];
        if field.starts_with('.') && !before.ends_with('*') {
            continue;
        }
        let lower = addr.to_ascii_lowercase();
        if host.is_some_and(|h| h.eq_ignore_ascii_case(addr))
            || short.is_some_and(|h| h.eq_ignore_ascii_case(addr))
            || [".local", ".internal", ".lan", ".ts.net"]
                .iter()
                .any(|d| lower.ends_with(d))
        {
            found(addr);
        }
    }
}

// The rules share one table. Only matches that are not keys may be compared
// with the repository. A key block is recognized even with just its first line.
fn candidates<'a>(text: &'a str, facts: &Facts) -> Vec<(Finding, Option<&'a str>)> {
    let mut out = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let start = out.len();
        let mut add = |kind, value| {
            out.push((
                Finding {
                    kind,
                    line: index + 1,
                },
                value,
            ))
        };
        homes(line, facts.home.as_deref(), |s| {
            add(Kind::HomePath, Some(s))
        });
        emails(line, |s| add(Kind::Email, Some(s)));
        for login in &facts.logins {
            named(line, login, |s| add(Kind::Login, Some(s)));
        }
        hosts(line, facts.host.as_deref(), |s| {
            add(Kind::PrivateHost, Some(s))
        });
        if dure_team::redact::holds_known_key(line) {
            add(Kind::Key, None);
        }
        out[start..].sort_by_key(|(_, s)| s.map(|v| v.as_ptr()));
    }
    out.dedup_by_key(|(finding, v)| (finding.kind, v.map(|s| s.as_ptr()), finding.line));
    out
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Search<'a> {
    Contents(&'a str),
    Path(&'a str),
}

// A committed path exempts only the occurrence in that path. An absolute home is never a tree entry.
fn searches<'a>(text: &'a str, kind: Kind, value: &'a str) -> impl Iterator<Item = Search<'a>> {
    let path = (kind != Kind::HomePath).then(|| {
        let at = value.as_ptr() as usize - text.as_ptr() as usize;
        let end = at + value.len();
        let boundary = |c| path_end(c) || c == '=';
        let before = text[..at].rsplit(boundary).next().unwrap_or_default();
        let after = text[end..]
            .split(boundary)
            .next()
            .unwrap_or_default()
            .trim_end_matches('.');
        &text[at - before.len()..end + after.len()]
    });
    // One tree entry is read at once. Searching all contents can take the time that is left.
    path.map(Search::Path)
        .into_iter()
        .chain(std::iter::once(Search::Contents(value)))
}

fn is_known(text: &str, kind: Kind, value: &str, known: &HashSet<Search<'_>>) -> bool {
    searches(text, kind, value).any(|search| known.contains(&search))
}

fn findings(text: &str, facts: &Facts, published: &HashSet<Search<'_>>) -> Vec<Finding> {
    let mut found = Vec::<Finding>::new();
    for (finding, value) in candidates(text, facts) {
        if value.is_some_and(|v| is_known(text, finding.kind, v, published)) {
            continue;
        }
        if found.len() == MAX {
            if found.iter().any(|f| f.kind == finding.kind) {
                continue;
            }
            // Keep the first line of every kind even in a long list of repeats.
            if let Some(i) = (1..MAX)
                .rev()
                .find(|&i| found[..i].iter().any(|f| f.kind == found[i].kind))
            {
                found.remove(i);
            }
        }
        found.push(finding);
    }
    found
}

// Never pass a match in argv, capture matching lines, invoke a textconv
// filter, or let a partial clone fetch missing objects on demand.
fn git(root: &Path) -> tokio::process::Command {
    let mut command = tokio::process::Command::new("git");
    command
        .current_dir(root)
        .args(["--no-replace-objects", "-c", "core.fsmonitor=false"])
        .env_clear()
        .envs(
            hebbian_bounded_process::person_launch::environment()
                .filter(|(name, _)| !name.to_string_lossy().starts_with("GIT_")),
        )
        .env("GIT_NO_LAZY_FETCH", "1")
        // Git before 2.45 doesn't know that variable: no way to a server is left to it.
        .env("GIT_ALLOW_PROTOCOL", "none")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command
}

async fn contains(root: &Path, commit: &str, search: Search<'_>) -> bool {
    let mut command = git(root);
    let query;
    let value = match search {
        Search::Contents(value) => {
            command.args(["grep", "--no-textconv", "-q", "-F", "-f", "-", commit, "--"]);
            value
        }
        Search::Path(path) => {
            // Resolve one tree entry on stdin. A range or a second revision could also exit zero.
            if path.starts_with('/') || path.contains("..") || path.contains(['\0', '\n', '\r']) {
                return false;
            }
            command.args(["rev-list", "--quiet", "--no-walk", "--stdin"]);
            query = format!("{commit}:{path}\n");
            &query
        }
    };
    let Ok(mut child) = command.stdin(Stdio::piped()).stdout(Stdio::null()).spawn() else {
        return false;
    };
    let Some(mut input) = child.stdin.take() else {
        return false;
    };
    if input.write_all(value.as_bytes()).await.is_err() {
        return false;
    }
    drop(input);
    child.wait().await.is_ok_and(|s| s.success())
}

async fn base(root: &Path, provider: &str) -> Option<String> {
    let from = match provider {
        "codex" => "refs/remotes/origin/HEAD^{commit}",
        "claude" => "HEAD^{commit}",
        _ => return None,
    };
    let out = git(root)
        .args(["rev-parse", "--verify", from])
        .output()
        .await
        .ok()?;
    let sha = std::str::from_utf8(&out.stdout).ok()?.trim();
    (out.status.success()
        && matches!(sha.len(), 40 | 64)
        && sha.bytes().all(|b| b.is_ascii_hexdigit()))
    .then(|| sha.to_owned())
}

async fn against_repository(
    text: &str,
    facts: &Facts,
    root: Option<&Path>,
    provider: &str,
    limit: Duration,
) -> Vec<Finding> {
    let mut published = HashSet::new();
    if let Some(root) = root {
        let deadline = tokio::time::Instant::now() + limit;
        let mut checked = HashSet::new();
        let mut commit = None;
        let mut remaining = MAX;
        'candidate: for (finding, value) in candidates(text, facts) {
            if remaining == 0 || tokio::time::Instant::now() >= deadline {
                break;
            }
            if let Some(value) = value {
                if commit.is_none() {
                    commit = tokio::time::timeout_at(deadline, base(root, provider))
                        .await
                        .ok()
                        .flatten();
                }
                let Some(commit) = &commit else { break };
                for search in searches(text, finding.kind, value) {
                    if checked.insert(search)
                        && tokio::time::Instant::now() < deadline
                        && tokio::time::timeout_at(deadline, contains(root, commit, search))
                            .await
                            .unwrap_or(false)
                    {
                        published.insert(search);
                    }
                    if published.contains(&search) {
                        continue 'candidate;
                    }
                }
            }
            remaining -= 1;
        }
    }
    findings(text, facts, &published)
}

async fn check(
    state: &ServiceState,
    root: Option<&Path>,
    provider: &str,
    text: &str,
) -> Vec<Finding> {
    let facts = Facts::read(&state.store, &state.agent_providers).await;
    against_repository(text, &facts, root, provider, LIMIT).await
}

pub(crate) fn refusal(provider: &str, findings: &[Finding]) -> BackendDispatchError {
    let mut message = explain("task", provider, findings);
    message.push_str(" Change the text or start here on this computer.");
    BackendDispatchError::terminal(CODE)
        .with_message(&message)
        .with_details(json!({"findings":findings}))
}

impl Kind {
    fn words(self) -> &'static str {
        match self {
            Kind::HomePath => "a home folder path",
            Kind::Email => "an email address",
            Kind::Login => "a Dure login",
            Kind::PrivateHost => "a private host",
            Kind::Key => "a key or token",
        }
    }
}

fn explain(subject: &str, provider: &str, findings: &[Finding]) -> String {
    let cloud = match provider {
        "codex" => "Codex Cloud",
        "claude" => "Claude's cloud",
        "antigravity" => "Antigravity Remote",
        _ => "the cloud",
    };
    let mut message = format!("This {subject} wasn't sent to {cloud}.");
    // The transport accepts a message of at most 512 bytes. The clients
    // have all the locations in the structured details.
    for (i, finding) in findings.iter().take(3).enumerate() {
        let what = finding.kind.words();
        let line = finding.line;
        message.push_str(&if i == 0 {
            format!(" Line {line} has {what}")
        } else {
            format!(", line {line} {what}")
        });
    }
    if findings.len() > 3 {
        message.push_str(&format!(", and {} more", findings.len() - 3));
    }
    message.push('.');
    message
}

/// Applies to one start. Only an explicit confirmation can survive a folder
/// question. A clean check never becomes the person's consent.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Checked {
    digest: dure_app::AgentSpawnPromptDigestV1,
    provider: String,
    project: String,
    confirmed: bool,
}

impl Checked {
    fn new(
        digest: dure_app::AgentSpawnPromptDigestV1,
        provider: &str,
        project: &crate::project_catalog::ProjectAuthority,
    ) -> Self {
        Self {
            digest,
            provider: provider.to_owned(),
            project: project.projection().id.clone(),
            confirmed: false,
        }
    }

    pub(crate) fn confirmation(&self) -> Option<dure_app::AgentSpawnPromptDigestV1> {
        self.confirmed.then(|| self.digest.clone())
    }

    /// The operation identifies the immutable plan. Apply still authorizes
    /// the actual text and checks that the saved digest covers that plan.
    pub(crate) fn after_wait(
        state: &ServiceState,
        receipt: &dure_app::AgentSpawnJournalReceiptV1,
    ) -> Option<Self> {
        let request = &receipt.plan.request;
        if !matches!(
            request.worktree,
            dure_app::AgentSpawnWorktreePolicyV1::Cloud { .. }
        ) {
            return None;
        }
        let folder = state
            .folder_questions
            .folders
            .of(&state.home, &receipt.operation_id)?;
        Some(Self {
            digest: folder.confirmed_prompt_digest?,
            provider: request.provider_id.as_str().to_owned(),
            project: request.project_id.as_str().to_owned(),
            confirmed: true,
        })
    }

    pub(crate) fn covers(&self, request: &dure_app::AgentSpawnPreviewRequestV1) -> bool {
        request.prompt_digest.as_ref() == Some(&self.digest)
            && request.provider_id.as_str() == self.provider
            && request.project_id.as_str() == self.project
    }
}

/// What the check before a start found clean. The start itself has to decide
/// the same: Git may answer the first time and be too slow the second, and the
/// person would read a refusal of a task that Dure sent to the cloud itself.
#[derive(Default)]
pub(crate) struct Clean(Mutex<VecDeque<(Checked, Instant)>>);

impl Clean {
    fn keep(&self, checked: Checked) {
        let mut kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.retain(|(other, at)| *other != checked && at.elapsed() < CLEAN_FOR);
        if kept.len() == 32 {
            kept.pop_front();
        }
        kept.push_back((checked, Instant::now()));
    }

    fn holds(&self, checked: &Checked) -> bool {
        let kept = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        kept.iter()
            .any(|(other, at)| other == checked && at.elapsed() < CLEAN_FOR)
    }

    #[cfg(test)]
    pub(crate) fn forget(&self) {
        self.0.lock().unwrap().clear();
    }
}

/// The check before a start, which the start then goes by.
pub(crate) async fn first_check(
    state: &ServiceState,
    project: Option<&crate::project_catalog::ProjectAuthority>,
    provider: &str,
    text: &str,
) -> Vec<Finding> {
    let found = check(state, project.map(|p| p.root()), provider, text).await;
    if found.is_empty()
        && let Some(project) = project
    {
        let digest = dure_app::AgentSpawnPromptDigestV1::sha256(text);
        state
            .cloud_tasks
            .keep(Checked::new(digest, provider, project));
    }
    found
}

/// Whether the cloud was given this start's task already, or may have been.
/// The conversation records that first and never sends the same message again.
pub(crate) async fn handed_over(
    state: &ServiceState,
    receipt: &dure_app::AgentSpawnJournalReceiptV1,
) -> bool {
    crate::agent_start::structured_prompt(state, receipt)
        .await
        .is_some()
}

pub(crate) async fn before_note(
    state: &ServiceState,
    project: &crate::project_catalog::ProjectAuthority,
    owned: bool,
    provider: &str,
    text: &str,
    confirmed: Option<&str>,
) -> Result<Checked, BackendDispatchError> {
    let digest = dure_app::AgentSpawnPromptDigestV1::sha256(text);
    let confirmed = confirmed == Some(digest.as_str());
    let checked = Checked::new(digest, provider, project);
    if !confirmed && !state.cloud_tasks.holds(&checked) {
        let found = check(state, (!owned).then(|| project.root()), provider, text).await;
        if !found.is_empty() {
            return Err(refusal(provider, &found));
        }
    }
    Ok(Checked {
        confirmed,
        ..checked
    })
}

pub(crate) async fn discard(
    state: &ServiceState,
    authority: &crate::BackendRequestAuthority,
    receipt: &dure_app::AgentSpawnJournalReceiptV1,
) -> Result<(), BackendDispatchError> {
    if receipt.last_sequence == 1 {
        crate::agent_spawn_discard::discard_as(state, authority, &receipt.operation_id, CODE)
            .await?;
    }
    Ok(())
}

pub(crate) async fn guard_apply(
    state: &ServiceState,
    authority: &crate::BackendRequestAuthority,
    receipt: &dure_app::AgentSpawnJournalReceiptV1,
    text: &str,
) -> Result<(), BackendDispatchError> {
    if handed_over(state, receipt).await {
        return Ok(());
    }
    let project = crate::projects_catalog_before_effects(state)
        .await
        .ok()
        .filter(|_| receipt.plan.authority.project_id.as_str() != receipt.plan.agent_id.as_str())
        .and_then(|catalog| crate::agent_start::execution_project(state, &catalog, receipt).ok())
        .filter(|p| crate::agent_spawn_apply::validate_project_authority(receipt, p).is_ok());
    let provider = receipt.plan.request.provider_id.as_str();
    let found = check(state, project.as_ref().map(|p| p.root()), provider, text).await;
    if found.is_empty() {
        return Ok(());
    }
    discard(state, authority, receipt).await?;
    Err(refusal(provider, &found))
}

#[cfg(test)]
mod tests;

pub(crate) mod later;
