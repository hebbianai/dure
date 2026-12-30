//! What this host already observes about a provider login: every limit
//! window the app's account usage meter last recorded and how its latest
//! check went (`dure_provider_profile::login_usage`, which the app's usage
//! meter reads with too), the provider account behind the login, and whether
//! the provider says the login is usable. Automatic recovery decides from it,
//! and `provider_recovery.get` serves it, so every client shows the facts
//! recovery acts on. Readers return unknown instead of failing; an unknown
//! fact never sets an account aside.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use dure_app::{
    ProviderAccountWeekV1, ProviderOrganizationKindV1, ProviderOrganizationV1,
    ProviderRecoverySignedOutV1,
};
use dure_provider_profile::login_usage::{
    ANTIGRAVITY_USAGE_CHECK, CODEX_LOGIN_EXPIRED, CODEX_NOT_SIGNED_IN, LoginUsageLocation,
    ResetWindowKindV1, UsageWindowV1, read_json, read_login_usage, shown_identifier,
};
pub use dure_provider_profile::login_usage::{
    LoginSignedOutV1, LoginUsageV1, SignedOutObservation, UsageCheckV1,
};
use serde::Serialize;
use serde_json::Value;

/// The file in CODEX_HOME that Codex keeps a login in.
pub const CODEX_CREDENTIAL_FILE: &str = "auth.json";

/// Unit tests keep system settings under each account. A spawned backend
/// gets its own system directory from the integration harness instead.
pub(crate) fn codex_system_directory(_account: &Path) -> PathBuf {
    #[cfg_attr(not(test), cfg(feature = "test-support"))]
    if cfg!(test) || std::env::var_os("DURE_TEST_CODEX_SYSTEM_DIR").is_none() {
        return _account.join("etc/codex");
    }
    dure_provider_profile::sign_in::codex_system_directory()
}

/// Where a Codex login's ID token names its ChatGPT plan.
const CODEX_PLAN_CLAIM: &str = "/https:~1~1api.openai.com~1auth/chatgpt_plan_type";
/// Where a Codex login's ID token names its ChatGPT user.
const CODEX_USER_CLAIM: &str = "/https:~1~1api.openai.com~1auth/chatgpt_user_id";
const MAX_LOGIN_RECORD_BYTES: u64 = 16 * 1024 * 1024;
/// Organization names longer than this are not shown.
const MAX_ORGANIZATION_NAME_CHARS: usize = 80;

/// The length of the shorter window that providers limit a login by.
pub const FIVE_HOURS_MS: i64 = 5 * 60 * 60 * 1000;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct ProviderLoginObservationV1 {
    pub usage: LoginUsageV1,
    pub pay_by_use: bool,
    /// The provider account this login signs in as, when the provider records
    /// it. Two logins with one account share its limits.
    pub account: Option<String>,
    /// The login's identity for recovery groups: both the provider account and
    /// its organization/workspace (Claude: `accountUuid` + `organizationUuid`;
    /// Codex: `tokens.account_id` + `chatgpt_user_id`). `None` when either part
    /// cannot be read, so recovery groups never merge two organizations or two
    /// users of one workspace (#4643).
    pub group_identity: Option<String>,
    /// The organization this login signs in to, when the provider records it.
    pub organization: Option<ProviderOrganizationV1>,
    /// False when the app's latest check found the login signed out.
    pub signed_in: Option<bool>,
    /// When and how a check found this login signed out, if any.
    pub signed_out: Option<LoginSignedOutV1>,
}

pub type MoveWindow<'a> = (&'a LaunchLimit, &'a [Option<String>]);

pub type ScopedWindow<'a> = (&'static str, Option<(&'static str, &'a str)>, UsageWindowV1);

/// What a login must have left for a task nobody sent there by name.
pub const ROOM_PERCENT: f64 = 15.0;

/// Whether a recent reading says how much of the plan is used.
pub fn measured(login: Option<&ProviderLoginObservationV1>, now: i64) -> bool {
    login.is_some_and(|ProviderLoginObservationV1 { usage, .. }| {
        (usage.five_hour.is_some() || usage.weekly.is_some())
            && (usage.captured_at_ms)
                .is_some_and(|at| dure_app::ProviderRecoveryUsageV1::is_recent(at, now))
    })
}

impl ProviderLoginObservationV1 {
    /// A recovery group alone cannot identify the provider's ambient login.
    pub fn allows_alternative(&self, source: &dure_app::AgentExecutionProfileV1) -> bool {
        self.signed_in != Some(false)
            && (!matches!(source, dure_app::AgentExecutionProfileV1::ProviderDefault)
                || self
                    .organization
                    .as_ref()
                    .is_some_and(|org| org.kind.is_some() && org.plan.is_some()))
    }

    /// How full the login's limiting window was at its latest reading, and
    /// when that reading was captured. `None` without a reading.
    pub fn limit_reading(&self) -> Option<(Option<f64>, i64)> {
        let used = self
            .usage
            .limiting_window()
            .map(|window| window.used_percent);
        Some((used, self.usage.captured_at_ms?))
    }

    /// When the login's limiting window resets, as the provider reported it.
    pub fn limit_resets_at_ms(&self) -> Option<i64> {
        self.usage.limiting_window()?.resets_at_ms
    }

    /// When the limit that stopped an agent at `stopped_at_ms` ended or will
    /// end, where the reading names no window used up now. One that has reset
    /// since is taken for that limit: its login can be used again. A newer
    /// reading shows that by a 5-hour window that began after the stop.
    pub fn stopped_limit_ends_at_ms(&self, stopped_at_ms: i64) -> Option<i64> {
        let reset = self.usage.reset_windows.iter();
        let began_since = self.usage.five_hour.filter(|window| {
            window.captured_at_ms > stopped_at_ms
                && window
                    .resets_at_ms
                    .is_none_or(|resets_at_ms| resets_at_ms - FIVE_HOURS_MS > stopped_at_ms)
        });
        reset
            .map(|window| window.reset_at_ms)
            .filter(|reset_at_ms| *reset_at_ms > stopped_at_ms)
            .min()
            .or(began_since.map(|window| window.captured_at_ms))
            .or_else(|| self.limit_resets_at_ms())
    }

    /// When the login's used-up limit window resets, if the app's latest
    /// reading found the limiting window used up and its reset is still
    /// ahead. A window short of its limit (Claude also reports a passing
    /// capacity throttle as a rate limit) or a reset already passed says
    /// nothing.
    pub fn used_up_until(&self, observed_at_ms: i64) -> Option<i64> {
        self.usage
            .limiting_window()
            .filter(|window| window.used_percent >= 100.0)?
            .resets_at_ms
            .filter(|resets_at_ms| *resets_at_ms > observed_at_ms)
    }

    /// When a login whose windows are used up can be used again: the last of
    /// their resets, while it is ahead. None where one says no reset.
    pub fn opens_at_ms(&self, now_ms: i64) -> Option<i64> {
        self.used_up_until(now_ms)?;
        let full = [self.usage.five_hour, self.usage.weekly]
            .into_iter()
            .flatten()
            .filter(|window| window.used_percent >= 100.0);
        full.map(|window| window.resets_at_ms)
            .collect::<Option<Vec<_>>>()?
            .into_iter()
            .max()
            .filter(|at| *at > now_ms)
    }

    /// Whether this login refuses an agent that runs `model` because that
    /// model's own weekly window is used up and has not reset, however old
    /// the reading, because use only grows until the reset. Without a
    /// selected model the provider picks one, so only the windows over every
    /// model apply.
    pub fn exhausted_for_model(&self, model: Option<&str>) -> bool {
        self.full_model_window(model).is_some()
    }

    /// Project included usage to the reset of each applicable window.
    /// Negative room counts against other logins. Unknown pace is not zero use.
    pub fn projected_room(&self, model: &str, now: i64) -> Option<f64> {
        let usage = &self.usage;
        // A separate budget does not identify which models it covers. The same
        // uncertainty that can prevent a start also prevents a higher effort.
        if self.pay_by_use
            || !usage.separate_limits.is_empty()
            || !usage.reset_windows.is_empty()
            || usage
                .last_check
                .as_ref()
                .is_some_and(|check| check.error.is_some())
        {
            return None;
        }
        // A fresh five-hour reading at zero with no reset has not started.
        // It contributes no pace of its own, even when it is the only window.
        let idle = |w: UsageWindowV1| {
            w.used_percent == 0.0
                && w.resets_at_ms.is_none()
                && w.captured_at_ms >= 0
                && dure_app::ProviderRecoveryUsageV1::is_recent(w.captured_at_ms, now)
        };
        let mut left = f64::INFINITY;
        if let Some(w) = usage.five_hour.filter(|w| !idle(*w)) {
            left = left.min(usage.pace.five_hour(w, now)?);
        }
        if let Some(w) = usage.weekly {
            left = left.min(usage.pace.weekly(w, now)?);
        }
        for w in self.model_windows(Some(model)) {
            left = left.min(usage.pace.model_weekly(&w.model, w.window, now)?);
        }
        if !usage.quota_groups.is_empty() || !usage.group_windows.is_empty() {
            let group = self.quota_group(Some(model))?;
            if usage.stale_unknown_groups.iter().any(|id| id == group)
                || usage.reset_group_windows.iter().any(|w| w.group == group)
            {
                return None;
            }
            let mut found = false;
            for w in usage.group_windows.iter().filter(|w| w.group == group) {
                found = true;
                if w.window != "5h" || !idle(w.usage) {
                    left = left.min(usage.pace.group(group, &w.window, w.usage, now)?);
                }
            }
            if !found {
                return None;
            }
        }
        left.is_finite().then_some(left)
    }

    fn model_windows<'a>(
        &'a self,
        model: Option<&'a str>,
    ) -> impl Iterator<Item = &'a dure_provider_profile::login_usage::ModelUsageWindowV1> {
        self.usage
            .model_weekly
            .iter()
            .filter(move |limited| model.is_some_and(|id| selects_model(id, &limited.model)))
    }

    fn full_model_window<'a>(&'a self, model: Option<&'a str>) -> Option<(i64, &'a str)> {
        self.model_windows(model)
            .filter(|limited| limited.window.used_percent >= 100.0)
            .filter_map(|limited| Some((limited.window.resets_at_ms?, limited.model.as_str())))
            .max()
    }

    /// Name the window that keeps the selected model waiting the longest.
    pub fn launch_limit(&self, model: Option<&str>, now: i64) -> Option<LaunchLimit> {
        let general = self.used_up_until(now).map(|at| {
            let weekly = self.usage.weekly == self.usage.limiting_window();
            LaunchLimit::new(if weekly { "weekly" } else { "5h" }, None, at)
        });
        let weekly = self
            .full_model_window(model)
            .map(|(at, name)| LaunchLimit::new("weekly", Some(("model", name.to_owned())), at));
        let group = self.used_up_group(model, now).and_then(|full| {
            let window = self.usage.group_windows.iter().find(|window| {
                window.group == full.group
                    && window.usage.used_percent >= 100.0
                    && window.usage.resets_at_ms == Some(full.resets_at_ms)
            })?;
            let kind = match window.window.as_str() {
                "5h" => "5h",
                "weekly" => "weekly",
                _ => "usage",
            };
            Some(LaunchLimit::new(
                kind,
                Some(("group", full.group)),
                full.resets_at_ms,
            ))
        });
        [general, weekly, group]
            .into_iter()
            .flatten()
            .max_by_key(|limit| limit.resets_at_ms)
    }

    /// The login's week, for agents that run `models`. One that hasn't started,
    /// or whose last one ended since the reading, loses nothing before a whole
    /// week. An agent without a selected
    /// model may run any, so it isn't sent to a login with a used-up model.
    pub fn week(&self, models: &[Option<&str>], now: i64) -> Option<ProviderAccountWeekV1> {
        let ends_at_ms = match self.usage.weekly {
            Some(weekly) => weekly.resets_at_ms,
            None => {
                let mut ended = self.usage.reset_windows.iter();
                ended.find(|window| window.kind == ResetWindowKindV1::Weekly)?;
                None
            }
        };
        let other_used_up = self
            .usage
            .model_weekly
            .iter()
            .any(|limited| limited.window.used_percent >= 100.0);
        Some(ProviderAccountWeekV1 {
            ends_at_ms: ends_at_ms.unwrap_or(now + ProviderAccountWeekV1::LENGTH_MS),
            spares_other_model: other_used_up
                && models
                    .iter()
                    .all(|model| model.is_some() && self.model_windows(*model).next().is_none()),
        })
    }

    /// How much is left of the week for an agent that runs `model`, in percent,
    /// and when that week ends. Its model's own weekly limit counts when it is
    /// the fuller one. `None` without a week.
    pub fn week_left(&self, model: Option<&str>, now: i64) -> Option<(u8, Option<i64>)> {
        self.week(&[model], now)?;
        let fullest = self
            .usage
            .weekly
            .into_iter()
            .chain(self.model_windows(model).map(|limited| limited.window))
            .max_by(|left, right| left.used_percent.total_cmp(&right.used_percent));
        let used = fullest.map_or(0.0, |window| window.used_percent);
        Some((
            (100.0 - used).clamp(0.0, 100.0).floor() as u8,
            fullest.and_then(|window| window.resets_at_ms),
        ))
    }

    /// A general reading cannot stand in for a missing model or group
    /// reading. Rank the fullest applicable window by the oldest evidence.
    pub(crate) fn move_window(
        &self,
        limit: &LaunchLimit,
        models: &[Option<String>],
    ) -> Option<UsageWindowV1> {
        let usage = &self.usage;
        let mut room = match &limit.identity {
            Some(("model", name)) => usage.model_weekly.iter().find(|m| m.model == *name)?.window,
            Some(("group", name)) => {
                usage
                    .group_windows
                    .iter()
                    .find(|g| g.group == *name && g.window == limit.window)?
                    .usage
            }
            None if limit.window == "weekly" => usage.weekly?,
            None if limit.window == "5h" => usage.five_hour?,
            _ => return None,
        };
        for model in models {
            if let Some(("group", name)) = &limit.identity
                && self.quota_group(model.as_deref()) != Some(name.as_str())
            {
                return None;
            }
            for window in self.launch_windows(model.as_deref()) {
                room.used_percent = room.used_percent.max(window.used_percent);
                room.captured_at_ms = room.captured_at_ms.min(window.captured_at_ms);
            }
        }
        Some(room)
    }

    /// The fullest window that applies to this launch. A model's own
    /// reading must never become the recovery reading for the whole login.
    pub(crate) fn launch_window(&self, model: Option<&str>) -> Option<UsageWindowV1> {
        self.launch_windows(model)
            .max_by(|left, right| left.used_percent.total_cmp(&right.used_percent))
    }

    /// Whether every window of the reading, each model's included, still has
    /// `percent` of its own room: paid usage is no room. For a start whose
    /// model the provider picks.
    pub fn has_included_room(&self, percent: f64) -> bool {
        let usage = &self.usage;
        [usage.five_hour, usage.weekly]
            .into_iter()
            .flatten()
            .chain(usage.model_weekly.iter().map(|limited| limited.window))
            .chain(usage.group_windows.iter().map(|window| window.usage))
            .all(|window| 100.0 - window.used_percent >= percent)
    }

    fn launch_windows<'a>(
        &'a self,
        model: Option<&'a str>,
    ) -> impl Iterator<Item = UsageWindowV1> + 'a {
        self.named_launch_windows(model).map(|(_, window)| window)
    }

    /// Keep each name attached. Different windows can have identical
    /// readings, even when one belongs to a different model.
    pub fn named_launch_windows<'a>(
        &'a self,
        model: Option<&'a str>,
    ) -> impl Iterator<Item = (&'static str, UsageWindowV1)> + 'a {
        self.scoped_launch_windows(model)
            .map(|(kind, _, window)| (kind, window))
    }

    /// Keep the provider's model or group identity for notices about a
    /// specific window, even when it resets with the general one.
    pub fn scoped_launch_windows<'a>(
        &'a self,
        model: Option<&'a str>,
    ) -> impl Iterator<Item = ScopedWindow<'a>> + 'a {
        let group = self.quota_group(model);
        // Include a full general window even when the login could keep
        // working on paid overage. It has no included room for a new Run.
        self.usage
            .five_hour
            .into_iter()
            .map(|w| ("5h", None, w))
            .chain(self.usage.weekly.map(|w| ("weekly", None, w)))
            .chain(self.model_windows(model).map(|limited| {
                (
                    "weekly",
                    Some(("model", limited.model.as_str())),
                    limited.window,
                )
            }))
            .chain(self.usage.group_windows.iter().filter_map(move |window| {
                let kind = match window.window.as_str() {
                    "5h" => "5h",
                    "weekly" => "weekly",
                    _ => "usage",
                };
                (Some(window.group.as_str()) == group).then_some((
                    kind,
                    Some(("group", window.group.as_str())),
                    window.usage,
                ))
            }))
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchLimit {
    pub window: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scope: Option<String>,
    // Two windows can have the same safe display name.
    #[serde(skip)]
    pub identity: Option<(&'static str, String)>,
    pub resets_at_ms: i64,
}

/// The provider's name for a limit's model or group of models, where a client
/// can show it.
pub fn shown_limit_scope(name: String) -> Option<String> {
    dure_provider_profile::login_usage::shown_model_name(&name).then_some(name)
}

impl LaunchLimit {
    /// The model or group of models it is for, by a name a client can show.
    /// `None` for a limit of every model.
    pub fn models(self) -> Option<String> {
        self.identity.and_then(|(_, name)| shown_limit_scope(name))
    }

    fn new(window: &'static str, scope: Option<(&'static str, String)>, resets_at_ms: i64) -> Self {
        let identity = scope.clone();
        let scope =
            scope.map(|(_, name)| shown_limit_scope(name).unwrap_or_else(|| "this model".into()));
        Self {
            window,
            identity,
            scope,
            resets_at_ms,
        }
    }
}

/// A group of the provider's models a login's usage reading found used up.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct UsedUpGroupV1 {
    pub group: String,
    /// When the group runs again: the last reset among its full windows.
    pub resets_at_ms: i64,
    /// When the reading that found it used up was captured.
    pub captured_at_ms: i64,
}

impl ProviderLoginObservationV1 {
    /// The quota group of `model` this login's latest reading found used up,
    /// and when it runs again (#1925): one of its windows reads full, and
    /// every full one resets after `observed_at_ms`, the last of them when
    /// the group runs again. A model with no group, a group with room, or a
    /// full window without a reset gives `None`: then nothing says when the
    /// group runs again.
    pub fn used_up_group(&self, model: Option<&str>, observed_at_ms: i64) -> Option<UsedUpGroupV1> {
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

    /// Whether the latest reading shows room for `model` in its quota group:
    /// it names the group's windows, and none of them is full.
    pub fn group_has_room(&self, model: Option<&str>) -> bool {
        let Some(group) = self.quota_group(model) else {
            return false;
        };
        let mut windows = self
            .usage
            .group_windows
            .iter()
            .filter(|window| window.group == group)
            .peekable();
        windows.peek().is_some() && windows.all(|window| window.usage.used_percent < 100.0)
    }

    /// The one group of the latest reading that limits `model`, by
    /// `dure_app::quota_group_for_model` over every group the reading names.
    pub fn quota_group(&self, model: Option<&str>) -> Option<&str> {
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
pub struct UsageCheckStampV1 {
    path: PathBuf,
    written: Option<(SystemTime, u64)>,
}

impl UsageCheckStampV1 {
    /// The file's stamp now, for a provider whose readings it holds.
    pub fn of(application_home: &Path, provider_id: &str) -> Option<Self> {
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
    pub fn changed(&self) -> bool {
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
pub struct RegisteredLoginObservationV1 {
    pub credential_generation: String,
    /// Whether a launch with this login finds it signed in, as recovery
    /// would find it; `None` when unknown.
    pub signed_in: Option<bool>,
    /// Whether the person still needs to answer agy's first terminal questions.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub first_setup_open: Option<bool>,
    /// When and how this host last saw the login signed out. Omitted unless
    /// signed out with a known timestamp or observation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signed_out: Option<LoginSignedOutV1>,
    /// When the provider says this sign-in ends (epoch milliseconds), when
    /// known and still signed in (for example, Claude's `loginExpiresAt`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub login_expires_at_ms: Option<i64>,
    /// The provider confirmed the login, beyond a stored credential.
    #[serde(skip)]
    pub confirmed: bool,
    /// The latest sign that the login was signed in: a usage reading, which
    /// only a signed-in login produces, or its credential being written.
    #[serde(skip)]
    pub renewed_at_ms: Option<i64>,
    /// `None` when nothing describes the login's use.
    pub usage: Option<LoginUsageV1>,
    /// The organization the login signs in to; omitted when unknown, which
    /// recovery treats as another organization than any agent's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub organization: Option<ProviderOrganizationV1>,
    /// Exact provider account + organization identity pair (`group_identity`),
    /// used when saving per-project allowed account sets (#4643).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider_identity: Option<String>,
}

pub fn supersedes_report(
    generation: &str,
    renewed_at_ms: Option<i64>,
    report: &ProviderRecoverySignedOutV1,
) -> bool {
    generation == report.profile.credential_generation
        && renewed_at_ms > Some(report.signed_out_at_ms)
}

impl RegisteredLoginObservationV1 {
    /// Whether this login was signed in after an Agent reported it signed
    /// out, so the report no longer describes it.
    pub(crate) fn supersedes(&self, report: &ProviderRecoverySignedOutV1) -> bool {
        supersedes_report(&self.credential_generation, self.renewed_at_ms, report)
    }

    /// Folds a standing Agent sign-out report into this login's observation.
    pub fn apply_signed_out_report(&mut self, report: &ProviderRecoverySignedOutV1) {
        if self.credential_generation != report.profile.credential_generation
            || self.supersedes(report)
        {
            return;
        }
        self.signed_in = Some(false);
        self.login_expires_at_ms = None;
        self.signed_out = LoginSignedOutV1::merge(
            self.signed_out,
            Some(LoginSignedOutV1 {
                since_ms: Some(report.signed_out_at_ms),
                last_seen: Some(SignedOutObservation::LoginRefused),
            }),
        );
    }
}

/// The login a provider has stored where a launch looks, as far as this host
/// can say without reading the secret.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct StoredLoginV1 {
    /// Whether one is stored; `None` when unknown.
    pub present: Option<bool>,
    /// When it was last written, by a sign-in or a renewed token.
    pub written_at_ms: Option<i64>,
    /// Whether `written_at_ms` is the write time of every store the provider
    /// reads this login from, so that an unchanged one is an unchanged login.
    pub covers_every_store: bool,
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
    fn usage(&self) -> LoginUsageLocation<'_> {
        LoginUsageLocation {
            application_home: self.application_home,
            profile_directory: self.profile_directory,
            reference_ids: self.reference_ids,
        }
    }
}

pub(crate) fn observe(
    provider_id: &str,
    location: &ProviderLoginLocationV1<'_>,
    observed_at_ms: i64,
) -> ProviderLoginObservationV1 {
    let reading = read_login_usage(provider_id, &location.usage(), observed_at_ms);
    let signed_out = reading.signed_out.then_some(false);
    match provider_id {
        "claude" => {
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
            let signed_out_detail = reading.usage.signed_out;
            let account_uuid = text(account("accountUuid"));
            let organization_uuid = text(account("organizationUuid"));
            let group_identity =
                group_identity_pair(account_uuid.as_deref(), organization_uuid.as_deref());
            ProviderLoginObservationV1 {
                usage: reading.usage,
                account: account_uuid,
                group_identity,
                organization: organization(
                    provider_id,
                    account("organizationUuid"),
                    account("organizationName"),
                    account("organizationType"),
                ),
                signed_in: None,
                signed_out: signed_out_detail,
                pay_by_use: false,
            }
        }
        "codex" => {
            let default = location.platform_home.join(".codex");
            let home = location.profile_directory.unwrap_or(&default);
            let auth = home.join(CODEX_CREDENTIAL_FILE);
            let mut usage = reading.usage;
            // An older check of a missing or expired file says nothing
            // about a login that Codex may now keep in the keyring.
            if matches!(
                usage
                    .last_check
                    .as_ref()
                    .and_then(|check| check.error.as_deref()),
                Some(CODEX_NOT_SIGNED_IN | CODEX_LOGIN_EXPIRED)
            ) && !auth.is_file()
            {
                let system = codex_system_directory(home);
                if !dure_provider_profile::sign_in::codex_uses_file_store(home, &system) {
                    usage.last_check = None;
                    usage.signed_out = None;
                }
            }
            let signed_in = signed_out.filter(|_| {
                usage
                    .last_check
                    .as_ref()
                    .is_some_and(|check| !codex_login_stored_since(check, &auth))
            });
            let signed_out_detail = signed_in.and(usage.signed_out);
            let auth = read_json(&auth, MAX_LOGIN_RECORD_BYTES);
            let tokens = auth.as_ref().and_then(|auth| auth.get("tokens"));
            let workspace = tokens.and_then(|tokens| tokens.get("account_id"));
            // The ChatGPT workspace is both the account and its organization;
            // the plan is a claim of the ID token the login stored.
            let claims = tokens
                .and_then(|tokens| tokens.get("id_token")?.as_str())
                .and_then(jwt_claims);
            let workspace_id = text(workspace);
            let user_id = text(
                claims
                    .as_ref()
                    .and_then(|claims| claims.pointer(CODEX_USER_CLAIM)),
            );
            let group_identity = group_identity_pair(workspace_id.as_deref(), user_id.as_deref());
            ProviderLoginObservationV1 {
                usage,
                pay_by_use: auth
                    .as_ref()
                    .is_some_and(|auth| auth["auth_mode"] == "apikey"),
                account: workspace_id,
                group_identity,
                organization: organization(
                    provider_id,
                    workspace,
                    None,
                    claims
                        .as_ref()
                        .and_then(|claims| claims.pointer(CODEX_PLAN_CLAIM)),
                ),
                signed_in,
                signed_out: signed_out_detail,
            }
        }
        // The shared reader returns Grok usage only for the default login.
        // A plan reading alone does not confirm a launch login.
        "grok" => {
            let auth = dure_provider_profile::usage_check::grok_reader::default_login_file(
                location.platform_home,
            );
            let signed_in = signed_out.filter(|_| {
                reading
                    .usage
                    .last_check
                    .as_ref()
                    .is_some_and(|check| !grok_login_stored_since(check, &auth))
            });
            let signed_out_detail = signed_in.and(reading.usage.signed_out);
            ProviderLoginObservationV1 {
                signed_in,
                signed_out: signed_out_detail,
                usage: reading.usage,
                ..ProviderLoginObservationV1::default()
            }
        }
        // Only Dure accounts are checked: the person's own agy login is in
        // their keychain, which the app never has agy use.
        "antigravity" => location
            .profile_directory
            .map(|directory| {
                let signed_in = signed_out.filter(|_| {
                    !dure_app::ANTIGRAVITY_ACCOUNT_INVOCATION_V1
                        .holds_login(directory)
                        .unwrap_or(false)
                });
                let signed_out_detail = signed_in.and(reading.usage.signed_out);
                ProviderLoginObservationV1 {
                    usage: reading.usage,
                    // The check finds the account signed out when it holds no
                    // login, so a login here now is a sign-in since.
                    signed_in,
                    signed_out: signed_out_detail,
                    ..ProviderLoginObservationV1::default()
                }
            })
            .unwrap_or_default(),
        _ => ProviderLoginObservationV1::default(),
    }
}

/// What Claude Code's `auth status --json` reported about the login.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ClaudeAuthStatus {
    SignedIn { login_expires_at_ms: Option<i64> },
    NotSignedIn,
    Expired { expired_at_ms: i64 },
}

impl ClaudeAuthStatus {
    pub fn is_signed_in(self) -> bool {
        matches!(self, Self::SignedIn { .. })
    }

    pub fn login_expires_at_ms(self) -> Option<i64> {
        match self {
            Self::SignedIn {
                login_expires_at_ms,
            } => login_expires_at_ms,
            Self::NotSignedIn | Self::Expired { .. } => None,
        }
    }

    pub(crate) fn signed_out_detail(self) -> Option<LoginSignedOutV1> {
        match self {
            Self::SignedIn { .. } => None,
            Self::NotSignedIn => Some(LoginSignedOutV1 {
                since_ms: None,
                last_seen: Some(SignedOutObservation::NotSignedIn),
            }),
            Self::Expired { expired_at_ms } => Some(LoginSignedOutV1 {
                since_ms: Some(expired_at_ms),
                last_seen: Some(SignedOutObservation::LoginExpired),
            }),
        }
    }
}

/// Claude Code's own `auth status --json` answer: not logged in, or a login
/// past `loginExpiresAt` (its refresh token's end), is signed out. A future
/// `loginExpiresAt` is kept alongside `SignedIn`.
pub(crate) fn claude_auth_status_detail(
    output: &[u8],
    observed_at_ms: i64,
) -> Option<ClaudeAuthStatus> {
    let status: Value = serde_json::from_slice(output).ok()?;
    if !status.get("loggedIn")?.as_bool()? {
        return Some(ClaudeAuthStatus::NotSignedIn);
    }
    let expires_at = status
        .get("loginExpiresAt")
        .and_then(Value::as_str)
        .and_then(|at| chrono::DateTime::parse_from_rfc3339(at).ok())
        .map(|at| at.timestamp_millis());
    Some(match expires_at {
        Some(expired_at_ms) if expired_at_ms <= observed_at_ms => {
            ClaudeAuthStatus::Expired { expired_at_ms }
        }
        login_expires_at_ms => ClaudeAuthStatus::SignedIn {
            login_expires_at_ms,
        },
    })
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

/// Whether a Codex login was stored in `auth` since `check` found the profile
/// signed out: a file where it found none, or one written since it found the
/// stored one unusable. A failed refresh leaves that one as it was; a
/// sign-in writes it.
fn codex_login_stored_since(check: &UsageCheckV1, auth: &Path) -> bool {
    fs::metadata(auth).is_ok_and(|auth| auth.is_file())
        && (check.error.as_deref() == Some(CODEX_NOT_SIGNED_IN)
            || file_written_at_ms(auth).is_some_and(|written| written > check.checked_at_ms))
}

fn grok_login_stored_since(check: &UsageCheckV1, auth: &Path) -> bool {
    fs::metadata(auth).is_ok_and(|auth| auth.is_file())
        && file_written_at_ms(auth).is_some_and(|written| written > check.checked_at_ms)
}

/// Encodes a `(account, organization)` or `(workspace, user)` pair for
/// recovery-group matching. Returns `None` when either half is missing so
/// recovery groups never merge two organizations or two users of one workspace.
fn group_identity_pair(first: Option<&str>, second: Option<&str>) -> Option<String> {
    let (first, second) = (first?, second?);
    serde_json::to_string(&(first, second)).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use dure_provider_profile::login_usage::ResetUsageWindowV1;

    #[test]
    fn work_level_pace_needs_every_applicable_window_and_preserves_overuse() {
        use dure_provider_profile::login_usage::ModelUsageWindowV1;
        let now = 100_000_000;
        let mut login = ProviderLoginObservationV1::default();
        let weekly = UsageWindowV1 {
            used_percent: 50.0,
            captured_at_ms: now,
            resets_at_ms: Some(now + 21_600_000),
        };
        login.usage.weekly = Some(weekly);
        login.usage.pace = serde_json::from_value(serde_json::json!([
            ["weekly", {"capturedAt":78400,"usedPercent":20,"resetsAt":121600}],
            [{"modelWeekly":"opus"}, {"capturedAt":78400,"usedPercent":30,"resetsAt":121600}]
        ]))
        .unwrap();
        login.usage.model_weekly.push(ModelUsageWindowV1 {
            model: "opus".into(),
            window: UsageWindowV1 {
                used_percent: 70.0,
                ..weekly
            },
        });
        assert_eq!(login.projected_room("claude-sonnet-5-6", now), Some(20.0));
        assert_eq!(login.projected_room("claude-opus-5-6", now), Some(-10.0));
        login.usage.five_hour = Some(weekly);
        assert_eq!(login.projected_room("claude-opus-5-6", now), None);
        login.usage.five_hour = None;
        login.pay_by_use = true;
        assert_eq!(login.projected_room("claude-sonnet-5-6", now), None);
    }

    #[test]
    fn work_level_pace_skips_only_an_untouched_five_hour_window() {
        let now = 100_000_000;
        let mut login = ProviderLoginObservationV1::default();
        let idle = UsageWindowV1 {
            used_percent: 0.0,
            captured_at_ms: now,
            resets_at_ms: None,
        };
        let model = "claude-opus-5-6";
        login.usage.five_hour = Some(idle);
        assert_eq!(login.projected_room(model, now), None);
        login.usage.weekly = Some(UsageWindowV1 {
            used_percent: 50.0,
            captured_at_ms: now,
            resets_at_ms: Some(now + 21_600_000),
        });
        login.usage.pace = serde_json::from_value(serde_json::json!([
            ["weekly", {"capturedAt":78400,"usedPercent":20,"resetsAt":121600}]
        ]))
        .unwrap();
        assert_eq!(login.projected_room(model, now), Some(20.0));
        for window in [
            UsageWindowV1 {
                used_percent: 0.01,
                ..idle
            },
            UsageWindowV1 {
                resets_at_ms: Some(now + 3_600_000),
                ..idle
            },
            UsageWindowV1 {
                captured_at_ms: 0,
                ..idle
            },
        ] {
            login.usage.five_hour = Some(window);
            assert_eq!(login.projected_room(model, now), None);
        }
        login.usage.five_hour = Some(idle);
        login.usage.last_check = Some(dure_provider_profile::login_usage::UsageCheckV1 {
            checked_at_ms: now,
            error: Some("unavailable".into()),
        });
        assert_eq!(login.projected_room(model, now), None);
    }

    #[test]
    fn work_level_pace_only_uses_the_models_own_group() {
        use dure_provider_profile::login_usage::GroupUsageWindowV1;
        let now = 100_000_000;
        let mut login = ProviderLoginObservationV1::default();
        login.usage.pace = serde_json::from_value(serde_json::json!([
            [{"group":{"group":"Gemini Models","window":"5h"}},
             {"capturedAt":96400,"usedPercent":20,"resetsAt":103600}]
        ]))
        .unwrap();
        let group = |name: &str, used_percent| GroupUsageWindowV1 {
            group: name.to_owned(),
            window: "5h".into(),
            usage: UsageWindowV1 {
                used_percent,
                captured_at_ms: now,
                resets_at_ms: Some(now + 3_600_000),
            },
        };
        login.usage.group_windows = vec![
            group("Claude and GPT models", 100.0),
            group("Gemini Models", 50.0),
        ];
        assert_eq!(login.projected_room("gemini-4-neon", now), Some(20.0));
        assert_eq!(login.projected_room("claude-opus-5-6", now), None);
        login
            .usage
            .stale_unknown_groups
            .push("Gemini Models".into());
        assert_eq!(login.projected_room("gemini-4-neon", now), None);
        login.usage.stale_unknown_groups.clear();
        login
            .usage
            .reset_group_windows
            .push(group("Gemini Models", 100.0));
        assert_eq!(login.projected_room("gemini-4-neon", now), None);
    }

    /// An agent that stopped while no backend ran: a window that has reset
    /// since was its limit, though the reading still names a later one (#2857).
    #[test]
    fn a_window_reset_since_the_stop_ends_its_limit() {
        let reading = ProviderLoginObservationV1 {
            usage: LoginUsageV1 {
                weekly: Some(UsageWindowV1 {
                    used_percent: 60.0,
                    resets_at_ms: Some(9_000),
                    captured_at_ms: 100,
                }),
                reset_windows: vec![ResetUsageWindowV1 {
                    kind: ResetWindowKindV1::FiveHour,
                    name: None,
                    reset_at_ms: 500,
                    captured_at_ms: 100,
                }],
                ..LoginUsageV1::default()
            },
            ..ProviderLoginObservationV1::default()
        };
        assert_eq!(reading.stopped_limit_ends_at_ms(400), Some(500));
        assert_eq!(reading.stopped_limit_ends_at_ms(500), Some(9_000));
        let nothing = ProviderLoginObservationV1::default();
        assert_eq!(nothing.stopped_limit_ends_at_ms(400), None);

        // Read again after the reset, the 5-hour window is a new one.
        let five_hours = |resets_at_ms| ProviderLoginObservationV1 {
            usage: LoginUsageV1 {
                five_hour: Some(UsageWindowV1 {
                    used_percent: 10.0,
                    resets_at_ms,
                    captured_at_ms: 800,
                }),
                ..LoginUsageV1::default()
            },
            ..ProviderLoginObservationV1::default()
        };
        let ends_at_ms = |resets_at_ms| five_hours(resets_at_ms).stopped_limit_ends_at_ms(400);
        assert_eq!(ends_at_ms(Some(FIVE_HOURS_MS + 500)), Some(800));
        assert_eq!(ends_at_ms(None), Some(800));
        let same_window = Some(FIVE_HOURS_MS + 300);
        assert_eq!(ends_at_ms(same_window), same_window);
    }

    /// Used up in both windows, a login opens at the later reset (#2857).
    #[test]
    fn a_used_up_login_opens_when_its_last_full_window_resets() {
        let opens_at_ms = |windows: [(f64, Option<i64>); 2]| {
            let [five_hour, weekly] = windows.map(|(used_percent, resets_at_ms)| {
                Some(UsageWindowV1 {
                    used_percent,
                    resets_at_ms,
                    captured_at_ms: 100,
                })
            });
            let usage = LoginUsageV1 {
                five_hour,
                weekly,
                ..LoginUsageV1::default()
            };
            let reading = ProviderLoginObservationV1 {
                usage,
                ..ProviderLoginObservationV1::default()
            };
            reading.opens_at_ms(400)
        };
        assert_eq!(
            opens_at_ms([(100.0, Some(500)), (100.0, Some(9_000))]),
            Some(9_000)
        );
        assert_eq!(
            opens_at_ms([(100.0, Some(500)), (40.0, Some(9_000))]),
            Some(500)
        );
        assert_eq!(opens_at_ms([(40.0, Some(500)), (40.0, Some(9_000))]), None);
        assert_eq!(opens_at_ms([(100.0, Some(300)), (40.0, None)]), None);
        assert_eq!(opens_at_ms([(100.0, Some(500)), (100.0, None)]), None);
    }
}
