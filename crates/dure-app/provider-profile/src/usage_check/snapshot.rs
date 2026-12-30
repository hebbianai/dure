//! The snapshot files the account usage check writes in a Dure home, one per
//! provider: each account's latest reading beside the check that produced
//! it. `login_usage` reads them back for the backend (#3202).

use serde::{Deserialize, Serialize};

/// One registered account's latest periodic usage check. `reading` is the
/// provider's last successful observation, kept beside the check that
/// produced it; a failed check records only its own attempt and error.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountUsageSnapshot<R> {
    pub credential_id: Option<String>,
    /// The name of the account's profile folder at its last check, by which a
    /// backend that registered the login under another ID finds this reading
    /// (#2859). Absent for the provider's default login.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile_directory_name: Option<String>,
    /// When the last successful check ran. A failed check keeps it and the
    /// reading.
    pub captured_at: Option<u64>,
    pub attempted_at: Option<u64>,
    pub error: Option<String>,
    /// The latest time the provider's own program was asked to renew the
    /// login, after a check it could not make until then, and how it went.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub renewal: Option<LoginRenewal>,
    /// A prior reading of each comparable quota, for this host only.
    #[serde(default, skip_serializing_if = "super::UsageComparison::is_empty")]
    pub pace: super::UsageComparison,
    /// When the check first saw this login signed out since its last
    /// successful reading, and the last signed-out fact it saw. Cleared on a
    /// successful reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub signed_out: Option<SnapshotSignedOut>,
    #[serde(flatten)]
    pub reading: R,
}

/// The last signed-out fact Dure observed for a login. Facts only — never a
/// guess about why the sign-in ended.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignedOutObservation {
    /// The provider refused the sign-in (HTTP 401 or agent auth failure).
    LoginRefused,
    /// The provider reported the sign-in expired.
    LoginExpired,
    /// The provider's own status check reported the account is not signed in.
    NotSignedIn,
    /// No stored sign-in was found for this account.
    NoStoredLogin,
    /// An observation a newer app recorded.
    #[serde(other)]
    Other,
}

impl SignedOutObservation {
    /// Maps a usage check error code to the signed-out fact it proves, if any.
    /// `claude_usage_login_expired` is intentionally excluded: Claude's access
    /// token expires routinely until Claude Code renews it.
    pub fn from_check_error(code: &str) -> Option<Self> {
        match code {
            "claude_usage_login_rejected" => Some(Self::LoginRefused),
            "codex_usage_login_expired" => Some(Self::LoginExpired),
            "grok_usage_not_signed_in" => Some(Self::NotSignedIn),
            "claude_usage_not_signed_in"
            | "codex_usage_not_signed_in"
            | "antigravity_usage_not_signed_in" => Some(Self::NoStoredLogin),
            _ => None,
        }
    }

    /// Precedence when combining multiple observations of one signed-out
    /// stretch: an active refusal or expiry outranks a later missing-login
    /// poll after the provider cleared its credential store.
    fn priority(self) -> u8 {
        match self {
            Self::LoginRefused => 4,
            Self::LoginExpired => 3,
            Self::NotSignedIn => 2,
            Self::NoStoredLogin => 1,
            Self::Other => 0,
        }
    }

    /// Keeps whichever observation says more directly what Dure saw.
    pub fn prefer(self, other: Self) -> Self {
        if other.priority() >= self.priority() {
            other
        } else {
            self
        }
    }
}

/// When an unbroken signed-out stretch started in the periodic usage check,
/// and the most informative signed-out fact observed during it.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SnapshotSignedOut {
    /// Epoch seconds when the stretch was first observed.
    pub since: u64,
    pub last_seen: SignedOutObservation,
}

/// How one renewal of an account's login went.
#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum LoginRenewalOutcome {
    /// Asked for and not finished: still running, or the app stopped.
    Started,
    /// The check read the account right after it.
    Renewed,
    /// The program ran, and the login was still expired after it.
    StillExpired,
    /// The program could not run or finish, or the check after it failed
    /// for another reason; `error` says which.
    Failed,
    /// An outcome a newer app recorded.
    #[serde(other)]
    Other,
}

/// One renewal of an account's login by the provider's own program.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LoginRenewal {
    pub requested_at: u64,
    pub outcome: LoginRenewalOutcome,
    /// The program's exit code, when it exited.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// What a Claude limit window covers. Windows the account usage response
/// names but Dure does not know yet are kept as `Other` under their name.
#[derive(Clone, Copy, Debug, Deserialize, Eq, Ord, PartialEq, PartialOrd, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum ClaudeUsageWindowKind {
    /// The 5-hour session window over every model.
    FiveHour,
    /// The weekly window over every model.
    Weekly,
    /// One model's own weekly window.
    ModelWeekly,
    #[serde(other)]
    Other,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeUsageWindow {
    /// The response's name for the window, such as `seven_day_opus`.
    pub id: String,
    pub kind: ClaudeUsageWindowKind,
    /// The model a `ModelWeekly` window limits, as Claude names it.
    pub model: Option<String>,
    pub used_percent: f64,
    /// Epoch seconds; `None` when the provider reports no reset.
    pub resets_at: Option<u64>,
}

/// The account's extra usage, which keeps it working past a full window.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeExtraUsage {
    /// False while extra usage cannot cover sends.
    pub is_enabled: bool,
    /// Share of the billing period's spend limit used; `None` without one.
    pub used_percent: Option<f64>,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClaudeUsageReading {
    pub windows: Vec<ClaudeUsageWindow>,
    /// `None` when the response did not report it, and in readings stored
    /// before Dure kept it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extra_usage: Option<ClaudeExtraUsage>,
}

/// A Codex workspace's credits beside one of its limits.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexCredits {
    pub has_credits: bool,
    pub unlimited: bool,
    pub balance: Option<String>,
}

/// One rate limit Codex reports as a budget of its own: the general Codex
/// budget has `limit_id` "codex"; a model's own budget has its own ID and
/// name.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexRateLimitUsage {
    pub limit_id: String,
    pub limit_name: Option<String>,
    pub used_percent: Option<f64>,
    pub used_percent_weekly: Option<f64>,
    pub resets_at: Option<u64>,
    pub weekly_resets_at: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub credits: Option<CodexCredits>,
}

/// What a Codex account's check read: its limits, and its earned resets.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CodexUsageReading {
    pub rate_limits: Vec<CodexRateLimitUsage>,
    /// Earned usage-limit resets, separate from per-bucket workspace credits.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rate_limit_resets_available: Option<u64>,
}

/// One quota an Antigravity account reported (#1925): a window over a group
/// of models, such as the Gemini models' five hours.
#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityUsageBucket {
    /// agy's ID for the quota, such as `gemini-5h`.
    pub id: String,
    /// The quota's name, as agy shows it.
    pub name: String,
    /// The group of models it limits, as agy names it.
    pub group: String,
    /// agy's name for its window, such as `5h` or `weekly`.
    pub window: String,
    pub used_percent: f64,
    /// Epoch seconds; `None` when agy reports no reset.
    pub resets_at: Option<u64>,
}

/// What an Antigravity account's check read: each quota agy reported.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AntigravityUsageReading {
    pub buckets: Vec<AntigravityUsageBucket>,
}

/// What Grok Build's check read: the use of the plan of the person's own
/// login, and whose plan it is.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GrokUsageReading {
    /// The login's email, when the program named it in the same check.
    pub email: Option<String>,
    /// The plan's name, as the program shows it.
    pub plan: Option<String>,
    /// How often the plan's allowance starts over, such as `weekly`.
    pub period: Option<String>,
    /// Always present in a successful reading.
    pub used_percent: Option<f64>,
    /// Epoch seconds; `None` when the program reports no reset.
    pub resets_at: Option<u64>,
    /// The account goes on past its plan without a limit, paid by use.
    pub unlimited_past_plan: bool,
}
