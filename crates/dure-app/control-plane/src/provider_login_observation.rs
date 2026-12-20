//! What this host already observes about a provider login: every limit
//! window the app's account usage meter last recorded and how its latest
//! check went, the provider account behind the login, and whether the
//! provider says the login is usable. Automatic recovery decides from it, and
//! `provider_recovery.get` serves it, so every client shows the facts
//! recovery acts on. Readers return unknown instead of failing; an unknown
//! fact never sets an account aside.

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use dure_app::{ProviderOrganizationKindV1, ProviderOrganizationV1, ProviderRecoverySignedOutV1};
use serde::{Serialize, Serializer};
use serde_json::Value;

/// The Claude statusLine collector writes one cache per profile directory
/// in the application home, keyed by that directory's name ("default" for
/// the provider's own login), as the app's account usage meter reads it.
const CLAUDE_USAGE_CACHE: &str = "usage/claude-rate-limits";
/// The app's account usage check keeps each provider's latest readings by
/// account ID in the application home, beside `accounts/`: Claude's from the
/// account usage request, Codex's from App Server.
const CLAUDE_USAGE_CHECK: &str = "claude-usage-snapshots.json";
const CODEX_USAGE_CACHE: &str = "codex-usage-snapshots.json";
/// The check found no Codex login stored.
const CODEX_NOT_SIGNED_IN: &str = "codex_usage_not_signed_in";
/// The check found a Codex login stored that App Server cannot use.
const CODEX_LOGIN_EXPIRED: &str = "codex_usage_login_expired";
const ANTIGRAVITY_USAGE_CHECK: &str = "antigravity-usage-snapshots.json";
const ANTIGRAVITY_NOT_SIGNED_IN: &str = "antigravity_usage_not_signed_in";
/// The file in CODEX_HOME that Codex keeps a login in.
pub(crate) const CODEX_CREDENTIAL_FILE: &str = "auth.json";
/// Where a Codex login's ID token names its ChatGPT plan.
const CODEX_PLAN_CLAIM: &str = "/https:~1~1api.openai.com~1auth/chatgpt_plan_type";
const MAX_USAGE_CACHE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LOGIN_RECORD_BYTES: u64 = 16 * 1024 * 1024;
/// Provider names longer than this are not shown or matched.
const MAX_PROVIDER_NAME_CHARS: usize = 64;
/// Organization names longer than this are not shown.
const MAX_ORGANIZATION_NAME_CHARS: usize = 80;

/// One provider limit window that had not reset when this host looked.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageWindowV1 {
    pub(crate) used_percent: f64,
    /// When the window resets, when the provider reported it.
    pub(crate) resets_at_ms: Option<i64>,
    /// When the reading that reported the window was captured.
    pub(crate) captured_at_ms: i64,
}

/// A model's own weekly window, by the provider's name for the model as it
/// gives it; recovery matches that name, and only a name fit to show is
/// served.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct ModelUsageWindowV1 {
    pub(crate) model: String,
    #[serde(flatten)]
    pub(crate) window: UsageWindowV1,
}

/// A window Dure does not know, by the provider's name for it; only a name
/// fit to show is served.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct OtherUsageWindowV1 {
    pub(crate) name: String,
    #[serde(flatten)]
    pub(crate) window: UsageWindowV1,
}

/// A window over one group of the provider's models, such as agy's "Gemini
/// Models" five hours, by the provider's names for the group and the window.
/// It never stands for the whole login; only names fit to show are served.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub(crate) struct GroupUsageWindowV1 {
    pub(crate) group: String,
    pub(crate) window: String,
    #[serde(flatten)]
    pub(crate) usage: UsageWindowV1,
}

/// What a window that reset was: one over every model, a model's own weekly
/// window, or one Dure does not know.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) enum ResetWindowKindV1 {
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
pub(crate) struct ResetUsageWindowV1 {
    pub(crate) kind: ResetWindowKindV1,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) name: Option<String>,
    pub(crate) reset_at_ms: i64,
    /// When the reading that reported the window was captured.
    pub(crate) captured_at_ms: i64,
}

/// Purchased credits, which keep an account working past a full window.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub(crate) struct UsageCreditsV1 {
    pub(crate) unlimited: bool,
    pub(crate) balance: Option<f64>,
}

/// The app's latest usage check, which may have failed since the reading.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct UsageCheckV1 {
    pub(crate) checked_at_ms: i64,
    pub(crate) error: Option<String>,
}

/// The app's latest renewal of the login through the provider's own program,
/// after a check it could not make until then, and how it went.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoginRenewalV1 {
    pub(crate) requested_at_ms: i64,
    /// As the app records it: `started` (not finished: running, or the app
    /// stopped), `renewed`, `stillExpired` or `failed`.
    pub(crate) outcome: String,
    /// The program's exit code, when it exited.
    pub(crate) exit_code: Option<i64>,
    /// Why it failed, for a failed one.
    pub(crate) error: Option<String>,
}

/// What this host last recorded about one login's use.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct LoginUsageV1 {
    /// When the reading behind the 5-hour and weekly windows was captured.
    pub(crate) captured_at_ms: Option<i64>,
    /// The fullest 5-hour and weekly windows over every model.
    pub(crate) five_hour: Option<UsageWindowV1>,
    pub(crate) weekly: Option<UsageWindowV1>,
    #[serde(serialize_with = "shown_model_windows")]
    pub(crate) model_weekly: Vec<ModelUsageWindowV1>,
    #[serde(serialize_with = "shown_other_windows")]
    pub(crate) other_windows: Vec<OtherUsageWindowV1>,
    #[serde(serialize_with = "shown_group_windows")]
    pub(crate) group_windows: Vec<GroupUsageWindowV1>,
    /// Every group of models the reading names, in name order, also those
    /// whose windows reset since: which group limits a model is decided over
    /// all of them, as the app does.
    #[serde(skip)]
    pub(crate) quota_groups: Vec<String>,
    #[serde(serialize_with = "shown_reset_windows")]
    pub(crate) reset_windows: Vec<ResetUsageWindowV1>,
    pub(crate) credits: Option<UsageCreditsV1>,
    /// How many usage resets the provider offers the account.
    pub(crate) usage_resets_available: Option<u64>,
    pub(crate) last_check: Option<UsageCheckV1>,
    pub(crate) last_renewal: Option<LoginRenewalV1>,
    /// Whether paid usage (Codex credits, Claude extra usage) keeps the
    /// account working past a full window.
    #[serde(skip)]
    pub(crate) paid_usage: bool,
}

impl LoginUsageV1 {
    /// Whether nothing served describes the login's use. A reading whose
    /// windows have all reset since still says when they reset.
    pub(crate) fn is_unknown(&self) -> bool {
        self.five_hour.is_none()
            && self.weekly.is_none()
            && !self.model_weekly.iter().any(ModelUsageWindowV1::is_shown)
            && !self.other_windows.iter().any(OtherUsageWindowV1::is_shown)
            && !self.group_windows.iter().any(GroupUsageWindowV1::is_shown)
            && !self.reset_windows.iter().any(ResetUsageWindowV1::is_shown)
            && self.credits.is_none()
            && self.usage_resets_available.is_none()
            && self.last_check.is_none()
            && self.last_renewal.is_none()
    }

    /// The window that limits the login over every model: the fuller of the
    /// 5-hour and weekly windows. A full window that paid usage keeps the
    /// account working past says nothing about the login's headroom.
    fn limiting_window(&self) -> Option<UsageWindowV1> {
        fuller([self.five_hour, self.weekly])
            .filter(|window| !(self.paid_usage && window.used_percent >= 100.0))
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct ProviderLoginObservationV1 {
    pub(crate) usage: LoginUsageV1,
    /// The provider account this login signs in as, when the provider records
    /// it. Two logins with one account share its limits.
    pub(crate) account: Option<String>,
    /// The organization this login signs in to, when the provider records it.
    pub(crate) organization: Option<ProviderOrganizationV1>,
    /// False when the app's latest check found the login signed out.
    pub(crate) signed_in: Option<bool>,
}

impl ProviderLoginObservationV1 {
    /// How full the login's limiting window was at its latest reading, and
    /// when that reading was captured. `None` without a reading.
    pub(crate) fn limit_reading(&self) -> Option<(Option<f64>, i64)> {
        let used = self
            .usage
            .limiting_window()
            .map(|window| window.used_percent);
        Some((used, self.usage.captured_at_ms?))
    }

    /// When the login's limiting window resets, as the provider reported it.
    pub(crate) fn limit_resets_at_ms(&self) -> Option<i64> {
        self.usage.limiting_window()?.resets_at_ms
    }

    /// When the login's used-up limit window resets, if the app's latest
    /// reading found the limiting window used up and its reset is still
    /// ahead. A window short of its limit (Claude also reports a passing
    /// capacity throttle as a rate limit) or a reset already passed says
    /// nothing.
    pub(crate) fn used_up_until(&self, observed_at_ms: i64) -> Option<i64> {
        self.usage
            .limiting_window()
            .filter(|window| window.used_percent >= 100.0)?
            .resets_at_ms
            .filter(|resets_at_ms| *resets_at_ms > observed_at_ms)
    }

    /// Whether this login refuses an agent that runs `model` because that
    /// model's own weekly window is used up and has not reset, however old
    /// the reading, because use only grows until the reset. Without a
    /// selected model the provider picks one, so only the windows over every
    /// model apply.
    pub(crate) fn exhausted_for_model(&self, model: Option<&str>) -> bool {
        model.is_some_and(|model| {
            self.usage.model_weekly.iter().any(|limited| {
                limited.window.used_percent >= 100.0
                    && limited.window.resets_at_ms.is_some()
                    && selects_model(model, &limited.model)
            })
        })
    }
}

/// A group of the provider's models a login's usage reading found used up.
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct UsedUpGroupV1 {
    pub(crate) group: String,
    /// When the group runs again: the last reset among its full windows.
    pub(crate) resets_at_ms: i64,
    /// When the reading that found it used up was captured.
    pub(crate) captured_at_ms: i64,
}

impl ProviderLoginObservationV1 {
    /// The quota group of `model` this login's latest reading found used up,
    /// and when it runs again (#1925): one of its windows reads full, and
    /// every full one resets after `observed_at_ms`, the last of them when
    /// the group runs again. A model with no group, a group with room, or a
    /// full window without a reset gives `None`: then nothing says when the
    /// group runs again.
    pub(crate) fn used_up_group(
        &self,
        model: Option<&str>,
        observed_at_ms: i64,
    ) -> Option<UsedUpGroupV1> {
        let group = self.quota_group(model)?;
        let mut resets_at_ms = None;
        for window in self
            .usage
            .group_windows
            .iter()
            .filter(|window| window.group == group && window.usage.used_percent >= 100.0)
        {
            let reset = window.usage.resets_at_ms?;
            if reset > observed_at_ms {
                resets_at_ms = resets_at_ms.max(Some(reset));
            }
        }
        Some(UsedUpGroupV1 {
            group: group.to_owned(),
            resets_at_ms: resets_at_ms?,
            captured_at_ms: self.usage.captured_at_ms?,
        })
    }

    /// The one group of the latest reading that limits `model`, by
    /// `dure_app::quota_group_for_model` over every group the reading names.
    pub(crate) fn quota_group(&self, model: Option<&str>) -> Option<&str> {
        let mut groups = self
            .usage
            .quota_groups
            .iter()
            .map(String::as_str)
            .chain(
                self.usage
                    .group_windows
                    .iter()
                    .map(|window| window.group.as_str()),
            )
            .collect::<Vec<_>>();
        groups.sort_unstable();
        groups.dedup();
        dure_app::quota_group_for_model(model, groups)
    }
}

/// When the app last wrote the file it keeps a provider's usage readings in,
/// so a reader tells whether a newer reading may have come without reading
/// it: for a provider whose readings all come from one file (agy).
#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct UsageCheckStampV1 {
    path: PathBuf,
    written: Option<(SystemTime, u64)>,
}

impl UsageCheckStampV1 {
    /// The file's stamp now, for a provider whose readings it holds.
    pub(crate) fn of(application_home: &Path, provider_id: &str) -> Option<Self> {
        let file = match provider_id {
            "antigravity" => ANTIGRAVITY_USAGE_CHECK,
            _ => return None,
        };
        let path = application_home.join(file);
        Some(Self {
            written: written(&path),
            path,
        })
    }

    /// Whether the file was written since, or appeared or went away.
    pub(crate) fn changed(&self) -> bool {
        written(&self.path) != self.written
    }
}

fn written(path: &Path) -> Option<(SystemTime, u64)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

/// One registered login as `provider_recovery.get` serves it.
#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct RegisteredLoginObservationV1 {
    pub(crate) credential_generation: String,
    /// Whether a launch with this login finds it signed in, as recovery
    /// would find it; `None` when unknown.
    pub(crate) signed_in: Option<bool>,
    /// The latest sign that the login was signed in: a usage reading, which
    /// only a signed-in login produces, or its credential being written.
    #[serde(skip)]
    pub(crate) renewed_at_ms: Option<i64>,
    /// `None` when nothing describes the login's use.
    pub(crate) usage: Option<LoginUsageV1>,
    /// The organization the login signs in to; omitted when unknown, which
    /// recovery treats as another organization than any agent's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) organization: Option<ProviderOrganizationV1>,
}

impl RegisteredLoginObservationV1 {
    /// Whether this login was signed in after an Agent reported it signed
    /// out, so the report no longer describes it.
    pub(crate) fn supersedes(&self, report: &ProviderRecoverySignedOutV1) -> bool {
        self.credential_generation == report.profile.credential_generation
            && self.renewed_at_ms > Some(report.signed_out_at_ms)
    }
}

/// The login a provider has stored where a launch looks, as far as this host
/// can say without reading the secret.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct StoredLoginV1 {
    /// Whether one is stored; `None` when unknown.
    pub(crate) present: Option<bool>,
    /// When it was last written, by a sign-in or a renewed token.
    pub(crate) written_at_ms: Option<i64>,
    /// Whether `written_at_ms` is the write time of every store the provider
    /// reads this login from, so that an unchanged one is an unchanged login.
    pub(crate) covers_every_store: bool,
}

/// Whether a model selection (`fable`, `claude-fable-5-2`, `opus[1m]`) runs
/// the model a window names (`Fable 5.1`, `Opus`). Windows name a model by
/// its family first; a selection names the family as one of its words.
fn selects_model(selection: &str, model: &str) -> bool {
    let Some(family) = model
        .split(|character: char| !character.is_ascii_alphanumeric())
        .find(|word| !word.is_empty())
    else {
        return false;
    };
    selection
        .split(|character: char| !character.is_ascii_alphanumeric())
        .any(|word| word.eq_ignore_ascii_case(family))
}

/// Where one login keeps its provider state: a registered profile directory,
/// or the platform home for the provider's default login.
pub(crate) struct ProviderLoginLocationV1<'a> {
    pub(crate) application_home: &'a Path,
    pub(crate) platform_home: &'a Path,
    pub(crate) profile_directory: Option<&'a Path>,
    /// Every account ID registered for this login; empty for the default.
    pub(crate) reference_ids: &'a [String],
}

impl ProviderLoginLocationV1<'_> {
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

pub(crate) fn observe(
    provider_id: &str,
    location: &ProviderLoginLocationV1<'_>,
    observed_at_ms: i64,
) -> ProviderLoginObservationV1 {
    match provider_id {
        "claude" => {
            let check = read_json(
                &location.application_home.join(CLAUDE_USAGE_CHECK),
                MAX_USAGE_CACHE_BYTES,
            )
            .map(|cache| claude_check(&cache, location, observed_at_ms))
            .unwrap_or_default();
            let key = match location.profile_directory {
                Some(directory) => directory.file_name().and_then(|name| name.to_str()),
                None => Some("default"),
            };
            let status_line = key
                .and_then(|key| {
                    read_json(
                        &location
                            .application_home
                            .join(CLAUDE_USAGE_CACHE)
                            .join(format!("{key}.json")),
                        MAX_USAGE_CACHE_BYTES,
                    )
                })
                .and_then(|cache| claude_status_line(&cache, observed_at_ms));
            // Without CLAUDE_CONFIG_DIR, Claude Code keeps it in the home root.
            let record = location
                .profile_directory
                .unwrap_or(location.platform_home)
                .join(".claude.json");
            let record = read_json(&record, MAX_LOGIN_RECORD_BYTES);
            let account = |field: &str| {
                record
                    .as_ref()
                    .and_then(|record| record.get("oauthAccount")?.get(field))
            };
            ProviderLoginObservationV1 {
                usage: with_newer_status_line(check, status_line),
                account: text(account("accountUuid")),
                organization: organization(
                    provider_id,
                    account("organizationUuid"),
                    account("organizationName"),
                    account("organizationType"),
                ),
                signed_in: None,
            }
        }
        "codex" => {
            let check = read_json(
                &location.application_home.join(CODEX_USAGE_CACHE),
                MAX_USAGE_CACHE_BYTES,
            )
            .map(|cache| codex_check(&cache, location, observed_at_ms))
            .unwrap_or_default();
            let auth = match location.profile_directory {
                Some(directory) => directory.join(CODEX_CREDENTIAL_FILE),
                None => location
                    .platform_home
                    .join(".codex")
                    .join(CODEX_CREDENTIAL_FILE),
            };
            let signed_in = check.signed_in.filter(|_| {
                !check
                    .usage
                    .last_check
                    .as_ref()
                    .is_some_and(|check| codex_login_stored_since(check, &auth))
            });
            let auth = read_json(&auth, MAX_LOGIN_RECORD_BYTES);
            let tokens = auth.as_ref().and_then(|auth| auth.get("tokens"));
            let workspace = tokens.and_then(|tokens| tokens.get("account_id"));
            // The ChatGPT workspace is both the account and its organization;
            // the plan is a claim of the ID token the login stored.
            let claims = tokens
                .and_then(|tokens| tokens.get("id_token")?.as_str())
                .and_then(jwt_claims);
            ProviderLoginObservationV1 {
                account: text(workspace),
                organization: organization(
                    provider_id,
                    workspace,
                    None,
                    claims
                        .as_ref()
                        .and_then(|claims| claims.pointer(CODEX_PLAN_CLAIM)),
                ),
                signed_in,
                ..check
            }
        }
        // Only Dure accounts are checked: the person's own agy login is in
        // their keychain, which the app never has agy use.
        "antigravity" => location
            .profile_directory
            .map(|directory| {
                let mut observation = read_json(
                    &location.application_home.join(ANTIGRAVITY_USAGE_CHECK),
                    MAX_USAGE_CACHE_BYTES,
                )
                .map(|cache| antigravity_check(&cache, location, observed_at_ms))
                .unwrap_or_default();
                // The check finds the account signed out when it holds no login,
                // so a login here now is a sign-in since.
                if dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1
                    .holds_login(directory)
                    .unwrap_or(false)
                {
                    observation.signed_in = observation.signed_in.filter(|signed_in| *signed_in);
                }
                observation
            })
            .unwrap_or_default(),
        _ => ProviderLoginObservationV1::default(),
    }
}

/// Claude Code's own `auth status --json` answer: not logged in, or a login
/// past `loginExpiresAt` (its refresh token's end), is signed out.
pub(crate) fn claude_auth_status(output: &[u8], observed_at_ms: i64) -> Option<bool> {
    let status: Value = serde_json::from_slice(output).ok()?;
    if !status.get("loggedIn")?.as_bool()? {
        return Some(false);
    }
    let expired = status
        .get("loginExpiresAt")
        .and_then(Value::as_str)
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .is_some_and(|at| at.timestamp_millis() <= observed_at_ms);
    Some(!expired)
}

/// When a credential file was last written.
pub(crate) fn file_written_at_ms(path: &Path) -> Option<i64> {
    let written = fs::metadata(path).ok()?.modified().ok()?;
    let since_epoch = written.duration_since(std::time::UNIX_EPOCH).ok()?;
    i64::try_from(since_epoch.as_millis()).ok()
}

/// When a Keychain item was last written, from the attributes `security
/// find-generic-password` lists: `"mdat"<timedate>=0x… "20261207151500Z\000"`,
/// in UTC.
pub(crate) fn keychain_item_written_at_ms(attributes: &[u8]) -> Option<i64> {
    let written = String::from_utf8_lossy(attributes)
        .lines()
        .find_map(|line| {
            line.trim_start()
                .strip_prefix("\"mdat\"<timedate>=")?
                .split('"')
                .nth(1)
                .map(|value| value.trim_end_matches("\\000").to_owned())
        })?;
    chrono::NaiveDateTime::parse_from_str(&written, "%Y%m%d%H%M%SZ")
        .ok()
        .map(|written| written.and_utc().timestamp_millis())
}

/// Whether the account listing shows a login signed in, from the login
/// stored for it (`dure_provider_profile::claude_login::stored_login`) and
/// the provider's own answer, as `dure recovery get` has shown it: a
/// confirmed-missing credential is signed out without asking, a stored one
/// is signed in unless the provider says otherwise, and with an unreadable
/// store only the provider's "logged in" counts, since that store can be why
/// it finds none. Recovery sets a target aside on the provider's answer
/// alone.
pub(crate) fn listed_sign_in(stored: Option<bool>, status: Option<bool>) -> Option<bool> {
    match (stored, status) {
        (Some(false), _) => Some(false),
        (Some(true), status) => status.or(Some(true)),
        (None, status) => status.filter(|signed_in| *signed_in),
    }
}

fn read_json(path: &Path, max_bytes: u64) -> Option<Value> {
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

/// An organization by the provider's ID for it, with its name when it is fit
/// to show (one line of at most `MAX_ORGANIZATION_NAME_CHARS` characters) and
/// the login's plan with whose organization it makes it.
fn organization(
    provider_id: &str,
    id: Option<&Value>,
    name: Option<&Value>,
    plan: Option<&Value>,
) -> Option<ProviderOrganizationV1> {
    let plan = text(plan).filter(|plan| shown_identifier(plan));
    Some(ProviderOrganizationV1 {
        id: text(id)?,
        name: text(name)
            .map(|name| name.trim().to_owned())
            .filter(|name| {
                !name.is_empty()
                    && name.chars().count() <= MAX_ORGANIZATION_NAME_CHARS
                    && !name.chars().any(char::is_control)
            }),
        kind: plan
            .as_deref()
            .and_then(|plan| plan_kind(provider_id, plan)),
        plan,
    })
}

/// Each provider's plan names, by whose organization the plan makes the
/// login's: an individual's own, or a company's. A plan not listed is not
/// known, so recovery treats its organization as another one.
const PLAN_KINDS: &[(&str, &[&str], ProviderOrganizationKindV1)] = &[
    (
        "claude",
        &["claude_free", "claude_pro", "claude_max"],
        ProviderOrganizationKindV1::Personal,
    ),
    (
        "claude",
        &["claude_team", "claude_enterprise"],
        ProviderOrganizationKindV1::Company,
    ),
    (
        "codex",
        &["free", "go", "plus", "pro", "prolite", "promax"],
        ProviderOrganizationKindV1::Personal,
    ),
    (
        "codex",
        &["team", "business", "enterprise", "edu", "education"],
        ProviderOrganizationKindV1::Company,
    ),
];

fn plan_kind(provider_id: &str, plan: &str) -> Option<ProviderOrganizationKindV1> {
    PLAN_KINDS
        .iter()
        .find(|(provider, plans, _)| *provider == provider_id && plans.contains(&plan))
        .map(|(_, _, kind)| *kind)
}

/// The claims of a JSON Web Token a provider stored for its login, read
/// without checking its signature: the provider's own record of the login,
/// not a credential this host verifies.
fn jwt_claims(token: &str) -> Option<Value> {
    use base64::Engine as _;
    let payload = token.split('.').nth(1)?;
    let source = base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(payload.trim_end_matches('='))
        .ok()?;
    serde_json::from_slice(&source).ok()
}

/// A provider's name for a model a client can show ("Fable 5.1"): a letter
/// or digit, then letters, digits, spaces, dots, underscores or hyphens.
fn shown_model_name(name: &str) -> bool {
    let mut characters = name.chars();
    characters.next().is_some_and(char::is_alphanumeric)
        && name.chars().count() <= MAX_PROVIDER_NAME_CHARS
        && characters.all(|character| {
            character.is_alphanumeric() || matches!(character, ' ' | '.' | '_' | '-')
        })
}

/// A provider's identifier, for a window Dure does not know or a plan, that
/// a client can show ("seven_day_lantern", "claude_max").
fn shown_identifier(name: &str) -> bool {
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
        Some(line) if line.captured_at_ms > check.captured_at_ms => LoginUsageV1 {
            captured_at_ms: line.captured_at_ms,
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
            ..check
        },
        _ => check,
    }
}

/// One entry of the app's account usage check with its time in milliseconds.
type CheckEntry<'a> = (i64, &'a Value);

/// Whether a Codex login was stored in `auth` since `check` found the profile
/// signed out: a file where it found none, or one written since it found the
/// stored one unusable. A failed refresh leaves that one as it was; a
/// sign-in writes it.
fn codex_login_stored_since(check: &UsageCheckV1, auth: &Path) -> bool {
    fs::metadata(auth).is_ok_and(|auth| auth.is_file())
        && (check.error.as_deref() == Some(CODEX_NOT_SIGNED_IN)
            || file_written_at_ms(auth).is_some_and(|written| written > check.checked_at_ms))
}

/// One login's entries in the app's account usage check: the newest
/// successful reading with its capture time, and the newest attempt, which may
/// have failed since.
fn latest_check<'a>(
    cache: &'a Value,
    location: &ProviderLoginLocationV1<'_>,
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
    location: &ProviderLoginLocationV1<'_>,
    observed_at_ms: i64,
) -> LoginUsageV1 {
    let (snapshot, attempt) = latest_check(cache, location, observed_at_ms);
    let last_check = usage_check(attempt);
    let last_renewal = login_renewal(attempt);
    let Some((captured_at_ms, snapshot)) = snapshot else {
        return LoginUsageV1 {
            last_check,
            last_renewal,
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
/// the account's budget, and whether the newest check, which may have failed
/// since, found it signed out.
fn codex_check(
    cache: &Value,
    location: &ProviderLoginLocationV1<'_>,
    observed_at_ms: i64,
) -> ProviderLoginObservationV1 {
    let (snapshot, attempt) = latest_check(cache, location, observed_at_ms);
    let general = snapshot.and_then(|(captured_at_ms, snapshot)| {
        let general = snapshot
            .get("rateLimits")?
            .as_array()?
            .iter()
            .find(|limit| limit.get("limitId").and_then(Value::as_str) == Some("codex"))?;
        Some((captured_at_ms, general))
    });
    let window = |used: &str, reset: &str, kind: &str| {
        let (captured_at_ms, general) = general?;
        check_window(general, used, reset, kind, captured_at_ms, observed_at_ms)
    };
    let credits = general
        .and_then(|(_, general)| general.get("credits"))
        .filter(|credits| credits.is_object())
        .map(codex_credits);
    let signed_out = attempt.is_some_and(|(attempted_at_ms, attempt)| {
        attempt
            .get("error")
            .and_then(Value::as_str)
            .is_some_and(|error| [CODEX_NOT_SIGNED_IN, CODEX_LOGIN_EXPIRED].contains(&error))
            && snapshot.is_none_or(|(captured_at_ms, _)| attempted_at_ms >= captured_at_ms)
    });
    ProviderLoginObservationV1 {
        usage: LoginUsageV1 {
            captured_at_ms: snapshot.map(|(captured_at_ms, _)| captured_at_ms),
            five_hour: window("usedPercent", "resetsAt", "fiveHour"),
            weekly: window("usedPercentWeekly", "weeklyResetsAt", "weekly"),
            credits,
            usage_resets_available: snapshot
                .and_then(|(_, snapshot)| snapshot.get("rateLimitResetsAvailable")?.as_u64()),
            last_check: usage_check(attempt),
            paid_usage: credits.is_some_and(|credits| {
                credits.unlimited || credits.balance.is_some_and(|balance| balance > 0.0)
            }),
            ..LoginUsageV1::default()
        },
        account: None,
        organization: None,
        signed_in: signed_out.then_some(false),
    }
}

/// The account's quotas from its newest successful check, each `{group,
/// window, usedPercent, resetsAt}`: a window over one group of agy's models,
/// never over every model, so none is the login's 5-hour or weekly window. A
/// quota whose reset has passed is left out until the next check reads it.
/// A newer check that found the account signed out says so.
fn antigravity_check(
    cache: &Value,
    location: &ProviderLoginLocationV1<'_>,
    observed_at_ms: i64,
) -> ProviderLoginObservationV1 {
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
    let group_windows = snapshot
        .map(|(captured_at_ms, _)| {
            buckets
                .iter()
                .filter_map(|bucket| {
                    let window = text(bucket.get("window"))?;
                    Some(GroupUsageWindowV1 {
                        group: text(bucket.get("group"))?,
                        usage: check_window(
                            bucket,
                            "usedPercent",
                            "resetsAt",
                            &window,
                            captured_at_ms,
                            observed_at_ms,
                        )?,
                        window,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    ProviderLoginObservationV1 {
        usage: LoginUsageV1 {
            captured_at_ms: snapshot.map(|(captured_at_ms, _)| captured_at_ms),
            group_windows,
            quota_groups,
            last_check: usage_check(attempt),
            ..LoginUsageV1::default()
        },
        signed_in: signed_out.then_some(false),
        ..ProviderLoginObservationV1::default()
    }
}

#[cfg(test)]
#[path = "provider_login_observation_tests.rs"]
mod tests;
