//! Shared private-detail detection and text redaction owner (#5647, #5696).
//!
//! One module owns both:
//! 1. Finding built-in private details (home folder paths, personal email
//!    addresses, registered Dure logins, private hosts/IPs) and project
//!    redaction profile matches, returning exact byte spans without duplicating
//!    scanners between cloud-task guards and redaction.
//! 2. Redacting text in place with Dure's built-in secret redactor
//!    (`dure_team::redact`), built-in private-detail matchers, and an optional
//!    per-project redaction profile.

use std::collections::{BTreeSet, HashSet};
use std::net::IpAddr;

use dure_app::{
    ProjectRedactionProfileV1, ProjectRedactionRuleAuthorV1, ProjectRedactionSpanV1,
    ProviderCredentialProfileStore as _, find_all_pattern_spans, is_exact_known_marker,
    unmasked_segments,
};
use serde::Serialize;

/// Maximum passes for convergence when redacting text (matches `dure_team::redact`).
const MAX_REDACT_PASSES: usize = 4;
const MIN_NAME: usize = 6;

/// Built-in private-detail facts read from this backend's environment and store.
#[derive(Default)]
pub(crate) struct Facts {
    pub(crate) home: Option<String>,
    pub(crate) host: Option<String>,
    pub(crate) logins: HashSet<String>,
}

impl Facts {
    pub(crate) fn add_login(&mut self, provider: &str, id: &str, name: &str) {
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

    pub(crate) async fn read(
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
    matches!(c, '가'..='힣' | 'ㄱ'..='ㅣ')
}

// An attached Korean particle is outside a Latin name or a path.
fn word(c: char) -> bool {
    c == '_' || (c.is_alphanumeric() && !hangul(c))
}

/// Byte spans of whole-word case-insensitive occurrences of `name` in `line`.
pub(crate) fn named_spans(line: &str, name: &str, mut found: impl FnMut(usize, usize)) {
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
            found(at, at + name.len());
        }
    }
}

pub(crate) fn path_end(c: char) -> bool {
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
pub(crate) fn own_home(rest: &str, home: &str) -> Option<usize> {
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

/// Byte spans of home folder paths in `line`.
pub(crate) fn home_spans(line: &str, home: Option<&str>, mut found: impl FnMut(usize, usize)) {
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
        found(at, end);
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

/// Byte spans of personal email addresses in `line`.
pub(crate) fn email_spans(line: &str, mut found: impl FnMut(usize, usize)) {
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
        let start = at - local.len();
        let end = at + 1 + domain.len();
        let value = &line[start..end];
        if dure_source_control::addresses::is_personal(value) {
            found(start, end);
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

/// Yields `(start, end)` byte ranges of non-empty runs of characters satisfying
/// `keep`.
fn token_runs<'a>(
    line: &'a str,
    keep: impl Fn(char) -> bool + 'a,
) -> impl Iterator<Item = (usize, usize)> + 'a {
    let mut iter = line.char_indices().peekable();
    std::iter::from_fn(move || {
        while let Some((start, ch)) = iter.next() {
            if !keep(ch) {
                continue;
            }
            let mut end = start + ch.len_utf8();
            while let Some(&(next_idx, next_ch)) = iter.peek() {
                if !keep(next_ch) {
                    break;
                }
                end = next_idx + next_ch.len_utf8();
                iter.next();
            }
            return Some((start, end));
        }
        None
    })
}

/// Byte spans of private host names and private/Tailscale IP addresses in `line`.
pub(crate) fn host_spans(line: &str, host: Option<&str>, mut found: impl FnMut(usize, usize)) {
    let short = host
        .and_then(|h| h.split_once('.'))
        .map(|(name, _)| name)
        .filter(|name| name.chars().count() >= MIN_NAME);
    for name in [host, short]
        .into_iter()
        .flatten()
        .filter(|s| !s.is_ascii())
    {
        named_spans(line, name, &mut found);
    }
    for (start, end) in token_runs(line, |c| c.is_ascii_hexdigit() || matches!(c, ':' | '.')) {
        let field = &line[start..end];
        if field.contains("::") || field.matches(':').count() >= 2 {
            let trimmed = field.trim_end_matches('.');
            if trimmed.parse().is_ok_and(private_ip) {
                found(start, start + trimmed.len());
            }
        }
    }
    for (start, end) in token_runs(line, |c| {
        c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
    }) {
        let field = &line[start..end];
        let lead = field.len() - field.trim_start_matches('.').len();
        let trimmed = field[lead..].trim_end_matches('.');
        if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("localhost") {
            continue;
        }
        let span_start = start + lead;
        if trimmed.parse().is_ok_and(private_ip) {
            found(span_start, span_start + trimmed.len());
            continue;
        }
        // A file name such as .env.local, but not the domain *.garden.internal.
        let before = &line[..start];
        if field.starts_with('.') && !before.ends_with('*') {
            continue;
        }
        let lower = trimmed.to_ascii_lowercase();
        if host.is_some_and(|h| h.eq_ignore_ascii_case(trimmed))
            || short.is_some_and(|h| h.eq_ignore_ascii_case(trimmed))
            || [".local", ".internal", ".lan", ".ts.net"]
                .iter()
                .any(|d| lower.ends_with(d))
        {
            found(span_start, span_start + trimmed.len());
        }
    }
}

/// Replacement counts by category (never carries matched values).
#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RedactCounts {
    pub(crate) home_path: usize,
    pub(crate) email: usize,
    pub(crate) login: usize,
    pub(crate) private_host: usize,
    pub(crate) secret: usize,
    pub(crate) project_pattern: usize,
}

impl RedactCounts {
    pub(crate) fn total(&self) -> usize {
        self.home_path
            + self.email
            + self.login
            + self.private_host
            + self.secret
            + self.project_pattern
    }
}

/// Result of redacting text with built-in rules and an optional project profile.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct RedactedText {
    pub(crate) text: String,
    pub(crate) counts: RedactCounts,
    pub(crate) rules: Vec<String>,
}

#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
enum SpanKind {
    BuiltinSecret,
    ProjectPattern,
    HomePath,
    Email,
    PrivateHost,
    Login,
    AgentProjectPattern,
}

struct ReplacementSpan {
    start: usize,
    end: usize,
    kind: SpanKind,
    replacement: String,
    rule_name: Option<String>,
}

/// Redacts `text` in unified span-merged passes using:
/// 1. Dure's built-in secret scanner (`dure_team::redact::find_spans`) on the
///    complete unmodified text (so neither project patterns nor embedded
///    markers can sever a credential, URL password, or PEM/PGP key block).
/// 2. Project profile custom patterns (`find_all_pattern_spans`).
/// 3. Built-in private details (home paths, personal emails, registered Dure
///    logins, private hosts/IPs) on unmasked segments.
///
/// Overlapping spans are merged on the unmodified text before replacement:
/// earliest start and longest span win, so a narrower pattern never leaks the
/// rest of an enclosing secret or path. Repeats up to [`MAX_REDACT_PASSES`]
/// until a pass makes no change so output is idempotent under re-redaction.
pub(crate) fn redact_text(
    text: &str,
    facts: &Facts,
    profile: Option<&ProjectRedactionProfileV1>,
) -> RedactedText {
    let mut current = text.to_owned();
    let mut counts = RedactCounts::default();
    let mut rules = BTreeSet::new();

    for _ in 0..MAX_REDACT_PASSES {
        let mut spans = Vec::new();
        for (start, end) in dure_team::redact::find_spans(&current) {
            if is_exact_known_marker(&current[start..end], profile) {
                continue;
            }
            spans.push(ReplacementSpan {
                start,
                end,
                kind: SpanKind::BuiltinSecret,
                replacement: dure_team::redact::REDACTED.into(),
                rule_name: None,
            });
        }
        if let Some(profile) = profile {
            spans.extend(to_replacement_spans(find_all_pattern_spans(
                &current, profile,
            )));
        }
        collect_builtin_detail_spans(&current, facts, profile, &mut spans);
        if spans.is_empty() {
            break;
        }
        let next = apply_spans(&current, spans, &mut counts, &mut rules);
        if next == current {
            break;
        }
        current = next;
    }

    RedactedText {
        text: current,
        counts,
        rules: rules.into_iter().collect(),
    }
}

fn to_replacement_spans(spans: Vec<ProjectRedactionSpanV1>) -> Vec<ReplacementSpan> {
    spans
        .into_iter()
        .map(|span| ReplacementSpan {
            start: span.start,
            end: span.end,
            kind: if span.added_by == Some(ProjectRedactionRuleAuthorV1::Agent) {
                SpanKind::AgentProjectPattern
            } else {
                SpanKind::ProjectPattern
            },
            replacement: span.replacement,
            rule_name: Some(span.rule_name),
        })
        .collect()
}

fn collect_builtin_detail_spans(
    text: &str,
    facts: &Facts,
    profile: Option<&ProjectRedactionProfileV1>,
    out: &mut Vec<ReplacementSpan>,
) {
    for (seg_offset, segment) in unmasked_segments(text, profile) {
        let mut line_start = 0;
        for line in segment.split_inclusive('\n') {
            let trimmed = line.strip_suffix('\n').unwrap_or(line);
            let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
            let base = seg_offset + line_start;
            home_spans(trimmed, facts.home.as_deref(), |start, end| {
                out.push(ReplacementSpan {
                    start: base + start,
                    end: base + end,
                    kind: SpanKind::HomePath,
                    replacement: "[redacted:home-path]".into(),
                    rule_name: None,
                });
            });
            email_spans(trimmed, |start, end| {
                out.push(ReplacementSpan {
                    start: base + start,
                    end: base + end,
                    kind: SpanKind::Email,
                    replacement: "[redacted:email]".into(),
                    rule_name: None,
                });
            });
            for login in &facts.logins {
                named_spans(trimmed, login, |start, end| {
                    out.push(ReplacementSpan {
                        start: base + start,
                        end: base + end,
                        kind: SpanKind::Login,
                        replacement: "[redacted:login]".into(),
                        rule_name: None,
                    });
                });
            }
            host_spans(trimmed, facts.host.as_deref(), |start, end| {
                out.push(ReplacementSpan {
                    start: base + start,
                    end: base + end,
                    kind: SpanKind::PrivateHost,
                    replacement: "[redacted:host]".into(),
                    rule_name: None,
                });
            });
            line_start += line.len();
        }
    }
}

fn apply_spans(
    text: &str,
    mut spans: Vec<ReplacementSpan>,
    counts: &mut RedactCounts,
    rules: &mut BTreeSet<String>,
) -> String {
    // Earlier start wins; at the same start, longer span wins; then higher
    // priority kind (project secret > project pattern > home > email > host > login).
    spans.sort_by(|left, right| {
        left.start
            .cmp(&right.start)
            .then_with(|| right.end.cmp(&left.end))
            .then_with(|| left.kind.cmp(&right.kind))
            .then_with(|| left.rule_name.cmp(&right.rule_name))
    });
    let mut merged: Vec<ReplacementSpan> = Vec::with_capacity(spans.len());
    for span in spans {
        if span.start >= span.end {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && span.start < last.end
        {
            // Extend to cover partial overlap so no tail escapes unredacted,
            // and record any absorbed project rule name.
            if span.end > last.end {
                last.end = span.end;
            }
            if let Some(name) = span.rule_name {
                rules.insert(name);
            }
            continue;
        }
        merged.push(span);
    }

    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for span in merged {
        out.push_str(&text[cursor..span.start]);
        out.push_str(&span.replacement);
        match span.kind {
            SpanKind::HomePath => counts.home_path += 1,
            SpanKind::Email => counts.email += 1,
            SpanKind::Login => counts.login += 1,
            SpanKind::PrivateHost => counts.private_host += 1,
            SpanKind::BuiltinSecret => counts.secret += 1,
            SpanKind::ProjectPattern | SpanKind::AgentProjectPattern => counts.project_pattern += 1,
        }
        if let Some(name) = span.rule_name {
            rules.insert(name);
        }
        cursor = span.end;
    }
    out.push_str(&text[cursor..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_app::{
        ProjectIdV1, ProjectRedactionPatternKindV1, ProjectRedactionPatternV1,
        ProjectRedactionRuleAuthorV1,
    };

    fn test_facts() -> Facts {
        let mut facts = Facts {
            home: Some("/vol/frost/teal".into()),
            host: Some("blue-box".into()),
            ..Facts::default()
        };
        facts.add_login("codex", "work7", "moonlight");
        facts
    }

    fn test_profile() -> ProjectRedactionProfileV1 {
        let mut profile =
            ProjectRedactionProfileV1::empty(ProjectIdV1::new("proj-alpha").unwrap(), 1000);
        profile
            .upsert_pattern(
                ProjectRedactionPatternV1 {
                    name: "corp-host".into(),
                    kind: ProjectRedactionPatternKindV1::Wildcard,
                    pattern: "*.corp.internal".into(),
                    case_sensitive: false,
                    replacement: None,
                    added_by: Some(ProjectRedactionRuleAuthorV1::Person),
                },
                1000,
            )
            .unwrap();
        profile
            .upsert_pattern(
                ProjectRedactionPatternV1 {
                    name: "account-id".into(),
                    kind: ProjectRedactionPatternKindV1::Wildcard,
                    pattern: "acct-*".into(),
                    case_sensitive: false,
                    replacement: None,
                    added_by: Some(ProjectRedactionRuleAuthorV1::Agent),
                },
                1000,
            )
            .unwrap();
        profile
    }

    #[test]
    fn redacts_builtins_and_project_patterns_and_is_idempotent() {
        let facts = test_facts();
        let profile = test_profile();
        let input = concat!(
            "Host blue-box at 10.2.3.4 reached https://db-01.corp.internal:5432\n",
            "User moonlight (work7) <alice@bird.dev> in /vol/frost/teal/work\n",
            "Account acct-9f2a1c used ghp_12345678901234567890\n",
        );

        let first = redact_text(input, &facts, Some(&profile));
        for leaked in [
            "blue-box",
            "10.2.3.4",
            "db-01.corp.internal",
            "moonlight",
            "work7",
            "alice@bird.dev",
            "/vol/frost/teal",
            "acct-9f2a1c",
            "ghp_12345678901234567890",
        ] {
            assert!(
                !first.text.contains(leaked),
                "leaked {leaked:?} in:\n{}",
                first.text
            );
        }

        assert!(
            first.text.contains("[redacted:corp-host]"),
            "{}",
            first.text
        );
        assert!(
            first.text.contains("[redacted:account-id]"),
            "{}",
            first.text
        );
        assert!(
            first.text.contains("[redacted:home-path]"),
            "{}",
            first.text
        );
        assert!(first.text.contains("[redacted:email]"), "{}", first.text);
        assert!(first.text.contains("[redacted:login]"), "{}", first.text);
        assert!(first.text.contains("[redacted:host]"), "{}", first.text);
        assert!(first.text.contains("[redacted]"), "{}", first.text);
        assert_eq!(first.rules, vec!["account-id", "corp-host"]);

        // Re-redacting already-redacted text changes nothing and counts 0 hits.
        let second = redact_text(&first.text, &facts, Some(&profile));
        assert_eq!(second.text, first.text);
        assert_eq!(second.counts.total(), 0);
        assert!(second.rules.is_empty());
    }

    #[test]
    fn works_without_project_profile_using_builtins_only() {
        let facts = test_facts();
        let out = redact_text("See /Users/lunarbird/app on sky.lan.", &facts, None);
        assert_eq!(out.text, "See [redacted:home-path] on [redacted:host].");
        assert_eq!(out.counts.home_path, 1);
        assert_eq!(out.counts.private_host, 1);
        assert_eq!(out.counts.total(), 2);
    }

    #[test]
    fn spoofed_redacted_marker_cannot_bypass_secret_or_profile_redaction() {
        let facts = test_facts();
        let profile = test_profile();
        let input = "spoof [redacted:ghp_12345678901234567890] and [redacted:acct-9f2a1c]";
        let out = redact_text(input, &facts, Some(&profile));
        assert!(
            !out.text.contains("ghp_12345678901234567890"),
            "{}",
            out.text
        );
        assert!(!out.text.contains("acct-9f2a1c"), "{}", out.text);
        assert!(out.counts.secret >= 1);
        assert_eq!(out.counts.project_pattern, 1);
    }

    #[test]
    fn pattern_substrings_and_embedded_markers_never_leak_enclosing_secrets() {
        let facts = test_facts();
        let mut profile = test_profile();
        profile
            .upsert_pattern(
                ProjectRedactionPatternV1 {
                    name: "tag".into(),
                    kind: ProjectRedactionPatternKindV1::Literal,
                    pattern: "abcd".into(),
                    case_sensitive: true,
                    replacement: None,
                    added_by: Some(ProjectRedactionRuleAuthorV1::Person),
                },
                1000,
            )
            .unwrap();

        let input = concat!(
            "https://user:abcdRealPass123@prod.com\r\n",
            "password=\"abcdRealPass123\"\r\n",
            "Authorization: Bearer abcdRealToken123456\r\n",
            "ghp_abcd12345678901234567890\r\n",
            "/Users/abcd/secret and alice@abcd.com and C:\\Users\\alice\\work\r\n",
            "postgres://admin:mySecretPass[redacted:host]@db.example.com\r\n",
            "password=\"[redacted:email]RealPass1234\"\r\n",
            "-----BEGIN PGP PRIVATE KEY BLOCK-----\n[redacted:host]\nabcd\nREAL_KEY_BODY\n-----END PGP PRIVATE KEY BLOCK-----\r\n",
        );

        let out = redact_text(input, &facts, Some(&profile));
        for leaked in [
            "abcdRealPass123",
            "RealPass123",
            "RealToken123456",
            "12345678901234567890",
            "/Users/abcd/secret",
            "alice@abcd.com",
            r"C:\Users\alice\work",
            "mySecretPass",
            "RealPass1234",
            "REAL_KEY_BODY",
        ] {
            assert!(
                !out.text.contains(leaked),
                "leaked {leaked:?} in:\n{}",
                out.text
            );
        }
        assert!(out.text.contains("\r\n"), "CRLF should be preserved");

        // Idempotent under re-redaction.
        let again = redact_text(&out.text, &facts, Some(&profile));
        assert_eq!(again.text, out.text);
        assert_eq!(again.counts.total(), 0);
    }

    #[test]
    fn agent_pattern_cannot_override_person_rule_or_builtin_home_path_and_pgp_comment_redacted() {
        let facts = test_facts();
        let mut profile =
            ProjectRedactionProfileV1::empty(ProjectIdV1::new("proj-a").unwrap(), 100);
        profile
            .upsert_pattern(
                ProjectRedactionPatternV1 {
                    name: "customer".into(),
                    kind: ProjectRedactionPatternKindV1::Literal,
                    pattern: "acme-corp".into(),
                    case_sensitive: false,
                    replacement: Some("[client]".into()),
                    added_by: Some(ProjectRedactionRuleAuthorV1::Person),
                },
                100,
            )
            .unwrap();
        // Agent adds lexicographically earlier rule names on equal spans.
        profile
            .upsert_pattern(
                ProjectRedactionPatternV1 {
                    name: "aa".into(),
                    kind: ProjectRedactionPatternKindV1::Literal,
                    pattern: "acme-corp".into(),
                    case_sensitive: false,
                    replacement: None,
                    added_by: Some(ProjectRedactionRuleAuthorV1::Agent),
                },
                101,
            )
            .unwrap();
        profile
            .upsert_pattern(
                ProjectRedactionPatternV1 {
                    name: "ab".into(),
                    kind: ProjectRedactionPatternKindV1::Literal,
                    pattern: "/Users/lunarbird/repo".into(),
                    case_sensitive: true,
                    replacement: None,
                    added_by: Some(ProjectRedactionRuleAuthorV1::Agent),
                },
                102,
            )
            .unwrap();

        let input = concat!(
            "Account acme-corp at /Users/lunarbird/repo\n",
            "-----BEGIN PGP PRIVATE KEY BLOCK-----\n",
            "Comment: [redacted]\n",
            "SECRET_KEY_MATERIAL_LINE\n",
            "-----END PGP PRIVATE KEY BLOCK-----\n",
        );
        let out = redact_text(input, &facts, Some(&profile));
        assert!(
            out.text
                .contains("Account [client] at [redacted:home-path]"),
            "{}",
            out.text
        );
        assert!(
            !out.text.contains("SECRET_KEY_MATERIAL_LINE"),
            "{}",
            out.text
        );
    }
}
