//! What this host recorded about one provider login's use, read from the
//! caches the app's usage meter keeps in the application home: every limit
//! window its account usage check and Claude's statusLine collector last
//! read, and how the latest check went. One reader for every reader of those
//! caches: the backend's login observation, which automatic recovery decides
//! from and `provider_recovery.get` serves, and the app's own usage meter, so
//! the app shows the numbers recovery acts on. Unknown instead of failing: an
//! unreadable cache describes nothing.

use std::fs;
use std::io::Read;
use std::path::Path;

use serde::{Deserialize, Serialize, Serializer};
use serde_json::Value;

pub use crate::usage_check::SignedOutObservation;

/// The folder in the application home where the Claude statusLine collector
/// keeps one reading per profile directory, keyed by that directory's name
/// ("default" for the provider's own login).
pub const CLAUDE_STATUS_LINE_READINGS: &str = "usage/claude-rate-limits";
/// The files in the application home where the app's account usage check
/// keeps each provider's latest readings by account ID: Claude's from the
/// account usage request, Codex's from App Server, Antigravity's from agy,
/// Grok Build's from `grok usage`.
pub const CLAUDE_USAGE_CHECK: &str = "claude-usage-snapshots.json";
pub const CODEX_USAGE_CHECK: &str = "codex-usage-snapshots.json";
pub const ANTIGRAVITY_USAGE_CHECK: &str = "antigravity-usage-snapshots.json";
pub const GROK_USAGE_CHECK: &str = "grok-usage-snapshots.json";
/// The check found no Codex login stored.
pub const CODEX_NOT_SIGNED_IN: &str = "codex_usage_not_signed_in";
/// The check found a Codex login stored that App Server cannot use.
pub const CODEX_LOGIN_EXPIRED: &str = "codex_usage_login_expired";
/// The check found no login in a Dure Antigravity account.
pub const ANTIGRAVITY_NOT_SIGNED_IN: &str = "antigravity_usage_not_signed_in";
/// The check found no Grok Build login, or one the program cannot use.
pub const GROK_NOT_SIGNED_IN: &str = "grok_usage_not_signed_in";
/// The check found no Grok Build that reports a plan's use.
pub const GROK_UNAVAILABLE_HERE: &str = "grok_usage_program_unavailable";

const MAX_USAGE_CACHE_BYTES: u64 = 4 * 1024 * 1024;
/// Provider names longer than this are not shown or matched.
const MAX_PROVIDER_NAME_CHARS: usize = 64;

/// One provider limit window that had not reset when this host looked.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageWindowV1 {
    pub used_percent: f64,
    /// When the window resets, when the provider reported it.
    pub resets_at_ms: Option<i64>,
    /// When the reading that reported the window was captured.
    pub captured_at_ms: i64,
}

/// A model's own weekly window, by the provider's name for the model as it
/// gives it; recovery matches that name, and only a name fit to show is
/// served.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct ModelUsageWindowV1 {
    pub model: String,
    #[serde(flatten)]
    pub window: UsageWindowV1,
}

/// A window Dure does not know, by the provider's name for it; only a name
/// fit to show is served.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct OtherUsageWindowV1 {
    pub name: String,
    #[serde(flatten)]
    pub window: UsageWindowV1,
}

/// A window over one group of the provider's models, such as agy's "Gemini
/// Models" five hours, by the provider's names for the group and the window.
/// It never stands for the whole login; only names fit to show are served.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GroupUsageWindowV1 {
    pub group: String,
    pub window: String,
    #[serde(flatten)]
    pub usage: UsageWindowV1,
}

/// One of a login's limits beside its general one, as Codex reports a
/// limit of its own for some models, by its name when the provider gives
/// one fit to show, with its 5-hour and weekly windows that had not reset.
/// Codex names a limit, not the models it covers, so recovery never matches
/// one to a model. Its identifier is never shown, so none is served and none
/// keeps a limit out.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SeparateLimitV1 {
    pub name: Option<String>,
    pub five_hour: Option<UsageWindowV1>,
    pub weekly: Option<UsageWindowV1>,
}

/// What a window that reset was: one over every model, a model's own weekly
/// window, or one Dure does not know.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ResetWindowKindV1 {
    FiveHour,
    Weekly,
    ModelWeekly,
    Other,
}

/// A window of the latest reading whose reset has passed with nothing newer
/// read since. The login's use started over then and how much since is
/// unknown, so it carries when it reset and never a share used. `name` is
/// the model of a model's own window, or the provider's name for a window
/// Dure does not know; only a name fit to show is served.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ResetUsageWindowV1 {
    pub kind: ResetWindowKindV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub reset_at_ms: i64,
    /// When the reading that reported the window was captured.
    pub captured_at_ms: i64,
}

/// Purchased credits, which keep an account working past a full window.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct UsageCreditsV1 {
    pub unlimited: bool,
    pub balance: Option<f64>,
}

/// Which reading the 5-hour and weekly windows come from.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum UsageSourceV1 {
    /// The app's account usage check.
    Check,
    /// An active Claude session's statusLine, read after the check.
    StatusLine,
}

/// The app's latest usage check, which may have failed since the reading.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UsageCheckV1 {
    pub checked_at_ms: i64,
    pub error: Option<String>,
}

/// What this host observed about since when and how a login is signed out.
/// Facts only — never a guess beyond what Dure saw.
#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginSignedOutV1 {
    /// Epoch milliseconds when this signed-out stretch was first observed
    /// (or when the provider said the sign-in expired). Absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub since_ms: Option<i64>,
    /// The last signed-out fact Dure observed. Absent when unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_seen: Option<SignedOutObservation>,
}

impl LoginSignedOutV1 {
    /// Whether this carries at least a timestamp or an observed fact.
    pub fn is_empty(self) -> bool {
        self.since_ms.is_none() && self.last_seen.is_none()
    }

    /// Combines two signed-out observations for the same signed-out stretch:
    /// keeps the earliest known timestamp and the most direct observation.
    pub fn merge(a: Option<Self>, b: Option<Self>) -> Option<Self> {
        let merged = match (a, b) {
            (None, None) => return None,
            (Some(one), None) | (None, Some(one)) => one,
            (Some(left), Some(right)) => Self {
                since_ms: match (left.since_ms, right.since_ms) {
                    (Some(l), Some(r)) => Some(l.min(r)),
                    (l, r) => l.or(r),
                },
                last_seen: match (left.last_seen, right.last_seen) {
                    (Some(l), Some(r)) => Some(l.prefer(r)),
                    (l, r) => l.or(r),
                },
            },
        };
        (!merged.is_empty()).then_some(merged)
    }
}

/// The app's latest renewal of the login through the provider's own program,
/// after a check it could not make until then, and how it went.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginRenewalV1 {
    pub requested_at_ms: i64,
    /// As the app records it: `started` (not finished: running, or the app
    /// stopped), `renewed`, `stillExpired` or `failed`.
    pub outcome: String,
    /// The program's exit code, when it exited.
    pub exit_code: Option<i64>,
    /// Why it failed, for a failed one.
    pub error: Option<String>,
}

/// What this host last recorded about one login's use.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginUsageV1 {
    /// Host-only evidence. Neither the CLI nor a client receives the history.
    #[serde(skip)]
    pub pace: crate::usage_check::UsageComparison,
    /// When the reading behind the 5-hour and weekly windows was captured.
    pub captured_at_ms: Option<i64>,
    /// Which reading that is; left out when there is none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub source: Option<UsageSourceV1>,
    /// The fullest 5-hour and weekly windows over every model.
    pub five_hour: Option<UsageWindowV1>,
    pub weekly: Option<UsageWindowV1>,
    #[serde(serialize_with = "shown_model_windows")]
    pub model_weekly: Vec<ModelUsageWindowV1>,
    #[serde(serialize_with = "shown_other_windows")]
    pub other_windows: Vec<OtherUsageWindowV1>,
    #[serde(serialize_with = "shown_group_windows")]
    pub group_windows: Vec<GroupUsageWindowV1>,
    /// Every group of models the reading names, in name order, also those
    /// whose windows reset since: which group limits a model is decided over
    /// all of them, here and in the app, so the names fit to show are served.
    /// Left out when empty, as for every provider but Antigravity.
    #[serde(serialize_with = "shown_names", skip_serializing_if = "Vec::is_empty")]
    pub quota_groups: Vec<String>,
    /// Left out when empty, as for every provider but Codex.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub separate_limits: Vec<SeparateLimitV1>,
    #[serde(serialize_with = "shown_reset_windows")]
    pub reset_windows: Vec<ResetUsageWindowV1>,
    pub credits: Option<UsageCreditsV1>,
    /// How many usage resets the provider offers the account.
    pub usage_resets_available: Option<u64>,
    pub last_check: Option<UsageCheckV1>,
    pub last_renewal: Option<LoginRenewalV1>,
    /// When the check saw this login signed out since its last reading, and
    /// what it saw. Omitted when signed in or unknown.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_out: Option<LoginSignedOutV1>,
    /// Whether paid usage (Codex credits, Claude extra usage) keeps the
    /// account working past a full window.
    #[serde(skip)]
    pub paid_usage: bool,
    /// Antigravity group windows whose reported `resetsAt` has already passed
    /// (`resets_at_ms <= observed_at_ms`), kept internal so post-reset checks
    /// can verify that a full window actually reset without changing the
    /// serialized usage shape (#5049).
    #[serde(skip)]
    pub reset_group_windows: Vec<GroupUsageWindowV1>,
    /// Antigravity quota groups that had an unknown-reset (`resetsAt: null`)
    /// bucket dropped because `observed_at_ms - captured_at_ms` exceeded its
    /// window length without a newer reading (#5049). Prevents surviving
    /// sibling windows from falsely proving room.
    #[serde(skip)]
    pub stale_unknown_groups: Vec<String>,
}

impl LoginUsageV1 {
    /// Whether nothing served describes the login's use. A reading whose
    /// windows have all reset since still says when they reset.
    pub fn is_unknown(&self) -> bool {
        self.five_hour.is_none()
            && self.weekly.is_none()
            && !self.model_weekly.iter().any(ModelUsageWindowV1::is_shown)
            && !self.other_windows.iter().any(OtherUsageWindowV1::is_shown)
            && !self.group_windows.iter().any(GroupUsageWindowV1::is_shown)
            && self.separate_limits.is_empty()
            && !self.reset_windows.iter().any(ResetUsageWindowV1::is_shown)
            && self.credits.is_none()
            && self.usage_resets_available.is_none()
            && self.last_check.is_none()
            && self.last_renewal.is_none()
            && self.signed_out.is_none()
    }

    /// The window that limits the login over every model: the fuller of the
    /// 5-hour and weekly windows. A full window that paid usage keeps the
    /// account working past says nothing about the login's headroom.
    pub fn limiting_window(&self) -> Option<UsageWindowV1> {
        fuller([self.five_hour, self.weekly])
            .filter(|window| !(self.paid_usage && window.used_percent >= 100.0))
    }
}

/// Which login's readings to read: the application home that keeps them, and
/// the login by its registered profile directory and every account ID
/// registered for it, or neither for the provider's default login. A login
/// with account IDs is never the default one, even when its folder is not
/// known.
pub struct LoginUsageLocation<'a> {
    pub application_home: &'a Path,
    pub profile_directory: Option<&'a Path>,
    /// Every account ID registered for this login; empty for the default.
    pub reference_ids: &'a [String],
}

impl LoginUsageLocation<'_> {
    /// Whether this is the provider's default login.
    fn is_default(&self) -> bool {
        self.profile_directory.is_none() && self.reference_ids.is_empty()
    }

    /// Whether an entry of the app's account usage check reads this login: one
    /// stored under an ID registered for it, or one that names its profile
    /// folder, since the app can keep the login under an ID of its own (#2859).
    /// A null ID is the default login.
    fn is_read_by(&self, entry: &Value) -> bool {
        match entry.get("credentialId") {
            Some(Value::String(id)) => {
                let folder = self.profile_directory.and_then(Path::file_name);
                self.reference_ids.contains(id)
                    || entry
                        .get("profileDirectoryName")
                        .and_then(Value::as_str)
                        .is_some_and(|name| folder == Some(name.as_ref()))
            }
            Some(Value::Null) | None => self.reference_ids.is_empty(),
            Some(_) => false,
        }
    }
}

/// What the app's usage meter last recorded about one login's use, and
/// whether its latest check, newer than any reading, found the login signed
/// out.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct LoginUsageReading {
    pub usage: LoginUsageV1,
    pub signed_out: bool,
}

/// One login's use as this host's caches describe it at `observed_at_ms`:
/// Claude's account usage check with its statusLine collector's reading of
/// the 5-hour and weekly windows when that one is newer, Codex's App Server
/// check, and the check of a Dure Antigravity account (the person's own agy
/// login is in their keychain, which the app never has agy use, so it is
/// never read), and Grok Build's of the person's own login. Any other provider, or a cache that cannot be read, gives
/// nothing.
pub fn read_login_usage(
    provider_id: &str,
    location: &LoginUsageLocation<'_>,
    observed_at_ms: i64,
) -> LoginUsageReading {
    let cache =
        |file: &str| read_json(&location.application_home.join(file), MAX_USAGE_CACHE_BYTES);
    match provider_id {
        "claude" => {
            let check = cache(CLAUDE_USAGE_CHECK)
                .map(|cache| claude_check(&cache, location, observed_at_ms))
                .unwrap_or_default();
            // The collector keeps a reading per profile folder, and the
            // default login's as `default`. A registered login whose folder
            // is not known reads none: the default login's would describe
            // another login.
            let key = match location.profile_directory {
                Some(directory) => directory.file_name().and_then(|name| name.to_str()),
                None if location.reference_ids.is_empty() => Some("default"),
                None => None,
            };
            let status_line = key
                .and_then(|key| {
                    read_json(
                        &location
                            .application_home
                            .join(CLAUDE_STATUS_LINE_READINGS)
                            .join(format!("{key}.json")),
                        MAX_USAGE_CACHE_BYTES,
                    )
                })
                .and_then(|cache| claude_status_line(&cache, observed_at_ms));
            LoginUsageReading {
                usage: with_newer_status_line(check, status_line),
                signed_out: false,
            }
        }
        "codex" => cache(CODEX_USAGE_CHECK)
            .map(|cache| codex_check(&cache, location, observed_at_ms))
            .unwrap_or_default(),
        // The person's own agy login, with no account IDs and no folder, is
        // never read. A registered login whose folder is not known is read
        // by its IDs, as its check records a failed attempt for it.
        "antigravity"
            if location.profile_directory.is_some() || !location.reference_ids.is_empty() =>
        {
            cache(ANTIGRAVITY_USAGE_CHECK)
                .map(|cache| antigravity_check(&cache, location, observed_at_ms))
                .unwrap_or_default()
        }
        // Only the person's own login is checked.
        "grok" if location.is_default() => cache(GROK_USAGE_CHECK)
            .map(|cache| grok_check(&cache, location, observed_at_ms))
            .unwrap_or_default(),
        _ => LoginUsageReading::default(),
    }
}

/// Whose plan the Grok Build check last read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct GrokAccountV1 {
    pub email: Option<String>,
    pub plan: Option<String>,
}

/// The person's own Grok Build account as its latest reading names it, so the
/// name shown is that of the account whose use is; `None` without a reading.
pub fn read_grok_account(application_home: &Path, observed_at_ms: i64) -> Option<GrokAccountV1> {
    let cache = read_json(
        &application_home.join(GROK_USAGE_CHECK),
        MAX_USAGE_CACHE_BYTES,
    )?;
    let location = LoginUsageLocation {
        application_home,
        profile_directory: None,
        reference_ids: &[],
    };
    let (_, snapshot) = grok_reading(&cache, &location, observed_at_ms).0?;
    Some(GrokAccountV1 {
        email: text(snapshot.get("email")),
        plan: text(snapshot.get("plan")),
    })
}

/// A JSON file of at most `max_bytes`; `None` when it is missing, larger,
/// not a regular file or not JSON.
pub fn read_json(path: &Path, max_bytes: u64) -> Option<Value> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > max_bytes {
        return None;
    }
    let mut source = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(max_bytes + 1)
        .read_to_end(&mut source)
        .ok()?;
    if source.len() as u64 > max_bytes {
        return None;
    }
    serde_json::from_slice(&source).ok()
}

fn text(value: Option<&Value>) -> Option<String> {
    value
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

/// A provider's name for a model a client can show ("Fable 5.1"): a letter
/// or digit, then letters, digits, spaces, dots, underscores or hyphens.
pub fn shown_model_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters.next().is_some_and(char::is_alphanumeric)
        && name.chars().count() <= MAX_PROVIDER_NAME_CHARS
        && characters.all(|character| {
            character.is_alphanumeric() || matches!(character, ' ' | '.' | '_' | '-')
        })
}

/// A provider's identifier, for a window Dure does not know or a plan, that
/// a client can show ("seven_day_lantern", "claude_max").
pub fn shown_identifier(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PROVIDER_NAME_CHARS
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_')
}

impl ModelUsageWindowV1 {
    fn is_shown(&self) -> bool {
        shown_model_name(&self.model)
    }
}

impl OtherUsageWindowV1 {
    fn is_shown(&self) -> bool {
        shown_identifier(&self.name)
    }
}

impl GroupUsageWindowV1 {
    fn is_shown(&self) -> bool {
        shown_model_name(&self.group)
            && (1..=16).contains(&self.window.len())
            && self
                .window
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
    }
}

impl ResetUsageWindowV1 {
    fn is_shown(&self) -> bool {
        match (self.kind, self.name.as_deref()) {
            (ResetWindowKindV1::FiveHour | ResetWindowKindV1::Weekly, None) => true,
            (ResetWindowKindV1::ModelWeekly, Some(model)) => shown_model_name(model),
            (ResetWindowKindV1::Other, Some(name)) => shown_identifier(name),
            _ => false,
        }
    }
}

fn shown_model_windows<S: Serializer>(
    windows: &[ModelUsageWindowV1],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(windows.iter().filter(|window| window.is_shown()))
}

fn shown_other_windows<S: Serializer>(
    windows: &[OtherUsageWindowV1],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(windows.iter().filter(|window| window.is_shown()))
}

fn shown_group_windows<S: Serializer>(
    windows: &[GroupUsageWindowV1],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(windows.iter().filter(|window| window.is_shown()))
}

fn shown_names<S: Serializer>(names: &[String], serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(names.iter().filter(|name| shown_model_name(name)))
}

fn shown_reset_windows<S: Serializer>(
    windows: &[ResetUsageWindowV1],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_seq(windows.iter().filter(|window| window.is_shown()))
}

fn percent(value: Option<&Value>) -> Option<f64> {
    value
        .and_then(Value::as_f64)
        .filter(|value| value.is_finite())
        .map(|value| value.clamp(0.0, 100.0))
}

/// Seconds since the epoch as milliseconds, when it is a valid time.
fn seconds_ms(value: Option<&Value>) -> Option<i64> {
    value
        .and_then(Value::as_i64)
        .filter(|seconds| *seconds >= 0)
        .and_then(|seconds| seconds.checked_mul(1000))
}

/// The fullest reported window; of equally full ones, the one that resets
/// last, since the limit holds until both have reset.
fn fuller(windows: impl IntoIterator<Item = Option<UsageWindowV1>>) -> Option<UsageWindowV1> {
    windows.into_iter().flatten().max_by(|a, b| {
        a.used_percent
            .total_cmp(&b.used_percent)
            .then(a.resets_at_ms.cmp(&b.resets_at_ms))
    })
}

/// `{captured_at, rate_limits: {five_hour, seven_day}}`, each window with
/// `used_percentage` and `resets_at` in seconds: the 5-hour and weekly
/// windows an active session last read.
fn claude_status_line(cache: &Value, observed_at_ms: i64) -> Option<LoginUsageV1> {
    let captured_at_ms = seconds_ms(cache.get("captured_at")).filter(|at| *at <= observed_at_ms)?;
    let limits = cache.get("rate_limits")?;
    let window = |name: &str| {
        let window = limits.get(name)?;
        let resets_at_ms =
            seconds_ms(window.get("resets_at")).filter(|reset| *reset > observed_at_ms)?;
        Some(UsageWindowV1 {
            used_percent: percent(window.get("used_percentage"))?,
            resets_at_ms: Some(resets_at_ms),
            captured_at_ms,
        })
    };
    // A window of the reading that has reset since says when.
    let reset = |name: &str, kind| {
        let window = limits.get(name)?;
        percent(window.get("used_percentage"))?;
        Some(ResetUsageWindowV1 {
            kind,
            name: None,
            reset_at_ms: seconds_ms(window.get("resets_at"))
                .filter(|reset| *reset <= observed_at_ms)?,
            captured_at_ms,
        })
    };
    Some(LoginUsageV1 {
        captured_at_ms: Some(captured_at_ms),
        source: Some(UsageSourceV1::StatusLine),
        five_hour: window("five_hour"),
        weekly: window("seven_day"),
        reset_windows: [
            reset("five_hour", ResetWindowKindV1::FiveHour),
            reset("seven_day", ResetWindowKindV1::Weekly),
        ]
        .into_iter()
        .flatten()
        .collect(),
        ..LoginUsageV1::default()
    })
}

/// The check's reading with the statusLine reading's 5-hour and weekly
/// windows when that one is newer, as an active session's is; a tie goes to
/// the check. Only the check records each model's window, the latest attempt
/// and extra usage, which covers either reading. The newer reading describes
/// the 5-hour and weekly windows, their resets included, in place of the
/// check's.
fn with_newer_status_line(check: LoginUsageV1, line: Option<LoginUsageV1>) -> LoginUsageV1 {
    match line {
        Some(line) if line.captured_at_ms > check.captured_at_ms => {
            let signed_out_at = check
                .last_check
                .as_ref()
                .map(|attempt| attempt.checked_at_ms)
                .max(check.signed_out.and_then(|detail| detail.since_ms));
            let signed_out = if line.captured_at_ms > signed_out_at {
                None
            } else {
                check.signed_out
            };
            LoginUsageV1 {
                captured_at_ms: line.captured_at_ms,
                source: line.source,
                reset_windows: line
                    .reset_windows
                    .into_iter()
                    .chain(check.reset_windows.into_iter().filter(|reset| {
                        matches!(
                            reset.kind,
                            ResetWindowKindV1::ModelWeekly | ResetWindowKindV1::Other
                        )
                    }))
                    .collect(),
                five_hour: line.five_hour,
                weekly: line.weekly,
                signed_out,
                ..check
            }
        }
        _ => check,
    }
}

/// One entry of the app's account usage check with its time in milliseconds.
type CheckEntry<'a> = (i64, &'a Value);

/// One login's entries in the app's account usage check: the newest
/// successful reading with its capture time, and the newest attempt, which may
/// have failed since.
fn latest_check<'a>(
    cache: &'a Value,
    location: &LoginUsageLocation<'_>,
    observed_at_ms: i64,
) -> (Option<CheckEntry<'a>>, Option<CheckEntry<'a>>) {
    let Some(entries) = cache
        .get("snapshots")
        .and_then(Value::as_array)
        .filter(|_| cache.get("schemaVersion").and_then(Value::as_u64) == Some(1))
    else {
        return (None, None);
    };
    let login = entries.iter().filter(|entry| location.is_read_by(entry));
    let newest = |field: &str| {
        login
            .clone()
            .filter_map(|entry| Some((seconds_ms(entry.get(field))?, entry)))
            .filter(|(at, _)| *at <= observed_at_ms)
            .max_by_key(|(at, _)| *at)
    };
    (newest("capturedAt"), newest("attemptedAt"))
}

/// The newest attempt and the error it failed with, if it failed.
fn usage_check(attempt: Option<CheckEntry<'_>>) -> Option<UsageCheckV1> {
    attempt.map(|(checked_at_ms, attempt)| UsageCheckV1 {
        checked_at_ms,
        error: text(attempt.get("error")),
    })
}

/// The signed-out stretch recorded by the periodic check, while no newer
/// successful reading superseded it. Falls back to `last_check`'s error for
/// snapshot caches written before `signedOut` was stored.
fn snapshot_signed_out(
    snapshot: Option<CheckEntry<'_>>,
    attempt: Option<CheckEntry<'_>>,
    observed_at_ms: i64,
) -> Option<LoginSignedOutV1> {
    let (attempted_at_ms, entry) = attempt?;
    if snapshot.is_some_and(|(captured_at_ms, _)| captured_at_ms > attempted_at_ms) {
        return None;
    }
    let from_record = entry.get("signedOut").and_then(|value| {
        let since_ms = seconds_ms(value.get("since")).filter(|at| *at <= observed_at_ms);
        let last_seen = value
            .get("lastSeen")
            .and_then(|raw| serde_json::from_value::<SignedOutObservation>(raw.clone()).ok())
            .filter(|obs| *obs != SignedOutObservation::Other);
        let detail = LoginSignedOutV1 {
            since_ms,
            last_seen,
        };
        (!detail.is_empty()).then_some(detail)
    });
    let from_error = entry
        .get("error")
        .and_then(Value::as_str)
        .and_then(SignedOutObservation::from_check_error)
        .map(|last_seen| LoginSignedOutV1 {
            since_ms: Some(attempted_at_ms),
            last_seen: Some(last_seen),
        });
    LoginSignedOutV1::merge(from_record, from_error)
}

/// The renewal the newest attempt records, `{requestedAt, outcome,
/// exitCode, error}`, with what is fit to show.
fn login_renewal(attempt: Option<CheckEntry<'_>>) -> Option<LoginRenewalV1> {
    let renewal = attempt?.1.get("renewal")?;
    Some(LoginRenewalV1 {
        requested_at_ms: seconds_ms(renewal.get("requestedAt"))?,
        outcome: text(renewal.get("outcome")).filter(|outcome| {
            outcome.len() <= 32 && outcome.bytes().all(|byte| byte.is_ascii_alphabetic())
        })?,
        exit_code: renewal.get("exitCode").and_then(Value::as_i64),
        error: text(renewal.get("error")).filter(|error| shown_identifier(error)),
    })
}

/// How long a window of `kind` (the check's kind, or agy's name for its
/// window) lasts, when Dure knows.
fn window_length_ms(kind: &str) -> Option<i64> {
    const HOUR_MS: i64 = 60 * 60 * 1000;
    match kind {
        "fiveHour" | "5h" => Some(5 * HOUR_MS),
        "weekly" | "modelWeekly" => Some(7 * 24 * HOUR_MS),
        // The shortest month.
        "monthly" => Some(28 * 24 * HOUR_MS),
        _ => None,
    }
}

/// One window of `kind` of the check reading captured at `captured_at_ms`,
/// while it has not reset. A window the reading reports no reset for had
/// not started (#2379): use after the reading starts it and it resets one
/// length later, so from then on its use is unknown and it is left out.
fn check_window(
    window: &Value,
    used: &str,
    reset: &str,
    kind: &str,
    captured_at_ms: i64,
    observed_at_ms: i64,
) -> Option<UsageWindowV1> {
    let resets_at_ms = match window.get(reset) {
        None | Some(Value::Null) => {
            let length = window_length_ms(kind);
            if length.is_some_and(|length| observed_at_ms.saturating_sub(captured_at_ms) > length) {
                return None;
            }
            None
        }
        reset => Some(seconds_ms(reset).filter(|reset| *reset > observed_at_ms)?),
    };
    Some(UsageWindowV1 {
        used_percent: percent(window.get(used))?,
        resets_at_ms,
        captured_at_ms,
    })
}

/// The server's meter kinds for the windows over every model, as its
/// `limits` rows name them; the app keeps such a row as an `other` window
/// under that name. The server says to classify a row on its kind, never on
/// a label.
const GENERAL_METER_KINDS: &[(&str, &str)] = &[("session", "fiveHour"), ("weekly_all", "weekly")];

/// A check window's kind, with a row the server names as a window over
/// every model read as that window.
fn window_kind(window: &Value) -> Option<&str> {
    let kind = window.get("kind")?.as_str()?;
    if kind != "other" {
        return Some(kind);
    }
    let id = window.get("id").and_then(Value::as_str);
    Some(
        GENERAL_METER_KINDS
            .iter()
            .find(|(name, _)| Some(*name) == id)
            .map_or(kind, |(_, general)| general),
    )
}

/// The check's windows by kind. A row the server names as a window over
/// every model is that window only when the response did not report the
/// window itself, whose own report wins, as the desktop reads a reading.
fn claude_windows(windows: &[Value]) -> Vec<(&str, &Value)> {
    let reported: Vec<&str> = windows
        .iter()
        .filter_map(|window| window.get("kind")?.as_str())
        .collect();
    windows
        .iter()
        .filter_map(|window| {
            let kind = window_kind(window)?;
            let repeated = window.get("kind").and_then(Value::as_str) != Some(kind)
                && reported.contains(&kind);
            (!repeated).then_some((kind, window))
        })
        .collect()
}

/// One window of the check reading captured at `captured_at_ms` whose reset
/// has passed. A separate window counts only when it was in use at the
/// reading: one at 0% says no more after its reset than before it.
fn reset_window(
    kind: &str,
    window: &Value,
    captured_at_ms: i64,
    observed_at_ms: i64,
) -> Option<ResetUsageWindowV1> {
    let reset_at_ms =
        seconds_ms(window.get("resetsAt")).filter(|reset| *reset <= observed_at_ms)?;
    let used = percent(window.get("usedPercent"))?;
    let (kind, name) = match kind {
        "fiveHour" => (ResetWindowKindV1::FiveHour, None),
        "weekly" => (ResetWindowKindV1::Weekly, None),
        "modelWeekly" => (
            ResetWindowKindV1::ModelWeekly,
            Some(text(window.get("model"))?),
        ),
        "other" => (ResetWindowKindV1::Other, Some(text(window.get("id"))?)),
        _ => return None,
    };
    (name.is_none() || used > 0.0).then_some(ResetUsageWindowV1 {
        kind,
        name,
        reset_at_ms,
        captured_at_ms,
    })
}

/// The account usage request's windows, each `{kind, id, model, usedPercent,
/// resetsAt}`, and its `extraUsage`, from one login's newest successful
/// check: the fullest 5-hour and weekly windows over every model, each
/// model's own weekly window, the windows Dure does not know, and those of
/// them that have reset since.
fn claude_check(
    cache: &Value,
    location: &LoginUsageLocation<'_>,
    observed_at_ms: i64,
) -> LoginUsageV1 {
    let (snapshot, attempt) = latest_check(cache, location, observed_at_ms);
    let last_check = usage_check(attempt);
    let last_renewal = login_renewal(attempt);
    let signed_out = snapshot_signed_out(snapshot, attempt, observed_at_ms);
    let Some((captured_at_ms, snapshot)) = snapshot else {
        return LoginUsageV1 {
            last_check,
            last_renewal,
            signed_out,
            ..LoginUsageV1::default()
        };
    };
    let windows = claude_windows(
        snapshot
            .get("windows")
            .and_then(Value::as_array)
            .map(Vec::as_slice)
            .unwrap_or_default(),
    );
    // Each window of the kind, with the reading of it while it has not reset.
    let of_kind = |kind: &'static str| {
        windows
            .iter()
            .filter(move |(of, _)| *of == kind)
            .map(move |(_, window)| {
                let current = check_window(
                    window,
                    "usedPercent",
                    "resetsAt",
                    kind,
                    captured_at_ms,
                    observed_at_ms,
                );
                (*window, current)
            })
    };
    LoginUsageV1 {
        captured_at_ms: Some(captured_at_ms),
        source: Some(UsageSourceV1::Check),
        pace: crate::usage_check::UsageComparison::from_value(&snapshot["pace"]),
        five_hour: fuller(of_kind("fiveHour").map(|(_, current)| current)),
        weekly: fuller(of_kind("weekly").map(|(_, current)| current)),
        model_weekly: of_kind("modelWeekly")
            .filter_map(|(window, current)| {
                Some(ModelUsageWindowV1 {
                    model: text(window.get("model"))?,
                    window: current?,
                })
            })
            .collect(),
        other_windows: of_kind("other")
            .filter_map(|(window, current)| {
                Some(OtherUsageWindowV1 {
                    name: text(window.get("id"))?,
                    window: current?,
                })
            })
            .collect(),
        reset_windows: windows
            .iter()
            .filter_map(|(kind, window)| reset_window(kind, window, captured_at_ms, observed_at_ms))
            .collect(),
        last_check,
        last_renewal,
        signed_out,
        paid_usage: snapshot.get("extraUsage").is_some_and(extra_usage_covers),
        ..LoginUsageV1::default()
    }
}

/// `{isEnabled, usedPercent}`: extra usage covers sends while it is enabled
/// and short of the period's spend limit, when it has one.
fn extra_usage_covers(extra_usage: &Value) -> bool {
    extra_usage.get("isEnabled").and_then(Value::as_bool) == Some(true)
        && match extra_usage.get("usedPercent") {
            None | Some(Value::Null) => true,
            used => percent(used).is_some_and(|used| used < 100.0),
        }
}

/// `{unlimited, balance}`, the balance a decimal string.
fn codex_credits(credits: &Value) -> UsageCreditsV1 {
    UsageCreditsV1 {
        unlimited: credits.get("unlimited").and_then(Value::as_bool) == Some(true),
        balance: credits
            .get("balance")
            .and_then(Value::as_str)
            .and_then(|balance| balance.trim().parse::<f64>().ok())
            .filter(|balance| balance.is_finite() && *balance >= 0.0),
    }
}

/// The login's newest App Server snapshot, whose general "codex" limit is
/// the account's budget and whose other limits are each some models' own,
/// and whether the newest check, which may have failed since, found it
/// signed out.
fn codex_check(
    cache: &Value,
    location: &LoginUsageLocation<'_>,
    observed_at_ms: i64,
) -> LoginUsageReading {
    let (snapshot, attempt) = latest_check(cache, location, observed_at_ms);
    let (captured_at_ms, limits) = snapshot
        .and_then(|(captured_at_ms, snapshot)| {
            Some((
                captured_at_ms,
                snapshot.get("rateLimits")?.as_array()?.as_slice(),
            ))
        })
        .unwrap_or_default();
    fn limit_id(limit: &Value) -> Option<&str> {
        limit.get("limitId").and_then(Value::as_str)
    }
    let windows = |limit: &Value| {
        let window = |used: &str, reset: &str, kind: &str| {
            check_window(limit, used, reset, kind, captured_at_ms, observed_at_ms)
        };
        (
            window("usedPercent", "resetsAt", "fiveHour"),
            window("usedPercentWeekly", "weeklyResetsAt", "weekly"),
        )
    };
    let general = limits.iter().find(|limit| limit_id(limit) == Some("codex"));
    let (five_hour, weekly) = general.map(windows).unwrap_or_default();
    let separate_limits = limits
        .iter()
        .filter(|limit| limit_id(limit) != Some("codex"))
        .filter_map(|limit| {
            let (five_hour, weekly) = windows(limit);
            (five_hour.is_some() || weekly.is_some()).then(|| SeparateLimitV1 {
                name: text(limit.get("limitName")).filter(|name| shown_model_name(name)),
                five_hour,
                weekly,
            })
        })
        .collect();
    let credits = general
        .and_then(|general| general.get("credits"))
        .filter(|credits| credits.is_object())
        .map(codex_credits);
    let signed_out = attempt.is_some_and(|(attempted_at_ms, attempt)| {
        attempt
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|error| [CODEX_NOT_SIGNED_IN, CODEX_LOGIN_EXPIRED].contains(&error))
            && snapshot.is_none_or(|(captured_at_ms, _)| attempted_at_ms >= captured_at_ms)
    });
    let signed_out_detail = signed_out
        .then(|| snapshot_signed_out(snapshot, attempt, observed_at_ms))
        .flatten();
    LoginUsageReading {
        usage: LoginUsageV1 {
            captured_at_ms: snapshot.map(|(captured_at_ms, _)| captured_at_ms),
            source: snapshot.map(|_| UsageSourceV1::Check),
            pace: snapshot
                .map(|(_, snapshot)| {
                    crate::usage_check::UsageComparison::from_value(&snapshot["pace"])
                })
                .unwrap_or_default(),
            five_hour,
            weekly,
            separate_limits,
            credits,
            usage_resets_available: snapshot
                .and_then(|(_, snapshot)| snapshot.get("rateLimitResetsAvailable")?.as_u64()),
            last_check: usage_check(attempt),
            signed_out: signed_out_detail,
            paid_usage: credits.is_some_and(|credits| {
                credits.unlimited || credits.balance.is_some_and(|balance| balance > 0.0)
            }),
            ..LoginUsageV1::default()
        },
        signed_out,
    }
}

/// The account's quotas from its newest successful check, each `{group,
/// window, usedPercent, resetsAt}`: a window over one group of agy's models,
/// never over every model, so none is the login's 5-hour or weekly window. A
/// quota whose reset has passed is left out until the next check reads it.
/// A newer check that found the account signed out says so.
fn antigravity_check(
    cache: &Value,
    location: &LoginUsageLocation<'_>,
    observed_at_ms: i64,
) -> LoginUsageReading {
    let (snapshot, attempt) = latest_check(cache, location, observed_at_ms);
    let signed_out = attempt.is_some_and(|(attempted_at_ms, attempt)| {
        attempt.get("error").and_then(Value::as_str) == Some(ANTIGRAVITY_NOT_SIGNED_IN)
            && snapshot.is_none_or(|(captured_at_ms, _)| attempted_at_ms >= captured_at_ms)
    });
    let buckets = snapshot
        .and_then(|(_, snapshot)| snapshot.get("buckets")?.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default();
    let mut quota_groups = buckets
        .iter()
        .filter_map(|bucket| text(bucket.get("group")))
        .collect::<Vec<_>>();
    quota_groups.sort_unstable();
    quota_groups.dedup();
    let mut group_windows = Vec::new();
    let mut reset_group_windows = Vec::new();
    let mut stale_unknown_groups = Vec::new();
    if let Some((captured_at_ms, _)) = snapshot {
        for bucket in buckets {
            let (Some(group), Some(window)) =
                (text(bucket.get("group")), text(bucket.get("window")))
            else {
                continue;
            };
            if let Some(usage) = check_window(
                bucket,
                "usedPercent",
                "resetsAt",
                &window,
                captured_at_ms,
                observed_at_ms,
            ) {
                group_windows.push(GroupUsageWindowV1 {
                    group,
                    window,
                    usage,
                });
                continue;
            }
            match bucket.get("resetsAt") {
                None | Some(Value::Null) => {
                    if window_length_ms(&window).is_some_and(|length| {
                        observed_at_ms.saturating_sub(captured_at_ms) > length
                    }) {
                        stale_unknown_groups.push(group);
                    }
                }
                reset => {
                    if let (Some(used_percent), Some(reset_ms)) = (
                        percent(bucket.get("usedPercent")),
                        seconds_ms(reset).filter(|reset| *reset <= observed_at_ms),
                    ) {
                        reset_group_windows.push(GroupUsageWindowV1 {
                            group,
                            window,
                            usage: UsageWindowV1 {
                                used_percent,
                                resets_at_ms: Some(reset_ms),
                                captured_at_ms,
                            },
                        });
                    }
                }
            }
        }
    }
    stale_unknown_groups.sort_unstable();
    stale_unknown_groups.dedup();
    let signed_out_detail = signed_out
        .then(|| snapshot_signed_out(snapshot, attempt, observed_at_ms))
        .flatten();
    LoginUsageReading {
        usage: LoginUsageV1 {
            captured_at_ms: snapshot.map(|(captured_at_ms, _)| captured_at_ms),
            source: snapshot.map(|_| UsageSourceV1::Check),
            pace: snapshot
                .map(|(_, snapshot)| {
                    crate::usage_check::UsageComparison::from_value(&snapshot["pace"])
                })
                .unwrap_or_default(),
            group_windows,
            quota_groups,
            last_check: usage_check(attempt),
            signed_out: signed_out_detail,
            reset_group_windows,
            stale_unknown_groups,
            ..LoginUsageV1::default()
        },
        signed_out,
    }
}

/// Grok Build's newest reading and newest attempt. An attempt that found no
/// login, or no program that reports a plan, leaves no reading: there is no
/// account here whose use it could still be.
fn grok_reading<'a>(
    cache: &'a Value,
    location: &LoginUsageLocation<'_>,
    observed_at_ms: i64,
) -> (Option<CheckEntry<'a>>, Option<CheckEntry<'a>>) {
    let (snapshot, attempt) = latest_check(cache, location, observed_at_ms);
    let gone = attempt
        .and_then(|(_, attempt)| attempt.get("error")?.as_str())
        .is_some_and(|error| [GROK_NOT_SIGNED_IN, GROK_UNAVAILABLE_HERE].contains(&error));
    (snapshot.filter(|_| !gone), attempt)
}

/// The plan's one allowance: the weekly window, or one named by how often it
/// starts over (`monthly`), `plan` when the program does not say. Paid use
/// without a limit past the plan is the account's credits.
fn grok_check(
    cache: &Value,
    location: &LoginUsageLocation<'_>,
    observed_at_ms: i64,
) -> LoginUsageReading {
    const DAY_MS: i64 = 24 * 60 * 60 * 1000;
    let (snapshot, attempt) = grok_reading(cache, location, observed_at_ms);
    let period = snapshot
        .and_then(|(_, reading)| text(reading.get("period")))
        .map(|period| period.to_ascii_lowercase())
        .filter(|period| shown_identifier(period))
        .unwrap_or_else(|| "plan".to_owned());
    let window = snapshot.and_then(|(captured_at_ms, reading)| {
        check_window(
            reading,
            "usedPercent",
            "resetsAt",
            &period,
            captured_at_ms,
            observed_at_ms,
        )
        // With neither a reset nor a known length it may have started over
        // at any time since: a day-old one says nothing about now.
        .filter(|window| {
            window.resets_at_ms.is_some()
                || window_length_ms(&period).is_some()
                || observed_at_ms.saturating_sub(captured_at_ms) <= DAY_MS
        })
    });
    let (weekly, other) = if period == "weekly" {
        (window, None)
    } else {
        (None, window)
    };
    let unlimited = snapshot.is_some_and(|(_, reading)| {
        reading.get("unlimitedPastPlan").and_then(Value::as_bool) == Some(true)
    });
    let signed_out = attempt.is_some_and(|(_, attempt)| {
        attempt.get("error").and_then(Value::as_str) == Some(GROK_NOT_SIGNED_IN)
    });
    let signed_out_detail = signed_out
        .then(|| snapshot_signed_out(snapshot, attempt, observed_at_ms))
        .flatten();
    LoginUsageReading {
        usage: LoginUsageV1 {
            captured_at_ms: snapshot.map(|(captured_at_ms, _)| captured_at_ms),
            source: snapshot.map(|_| UsageSourceV1::Check),
            weekly,
            other_windows: other
                .map(|window| OtherUsageWindowV1 {
                    name: period,
                    window,
                })
                .into_iter()
                .collect(),
            credits: unlimited.then_some(UsageCreditsV1 {
                unlimited: true,
                balance: None,
            }),
            last_check: usage_check(attempt),
            signed_out: signed_out_detail,
            paid_usage: unlimited,
            ..LoginUsageV1::default()
        },
        signed_out,
    }
}

#[cfg(test)]
#[path = "login_usage_tests.rs"]
mod tests;
