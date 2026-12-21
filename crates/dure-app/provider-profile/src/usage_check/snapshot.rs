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
    #[serde(flatten)]
    pub reading: R,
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
