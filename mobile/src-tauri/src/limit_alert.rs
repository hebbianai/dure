//! What an alert about agents stopped at a usage limit says from the facts the
//! computer sent (`LimitFacts`), in the phone's language and by its clock. The
//! sentences are the desktop's (`limitNoticeMessage`); the screen writes them
//! into the alert mirror (`limitAlert.ts`).

use serde::{Deserialize, Deserializer, Serialize};

/// The sentences, with `{slot}`s for the names and the time.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct LimitCopy {
    this_account: String,
    stopped_one: String,
    unknown_reset: String,
    wait_one: String,
    wait_many: String,
    resume_one: String,
    resume_many: String,
    mixed_one: String,
    mixed_many: String,
    five_hour_limit: String,
    weekly_limit: String,
    usage_limit: String,
    this_model: String,
    model_limited: String,
    account_limited: String,
    clock: ClockCopy,
}

/// The sentences, or None for any this version can't read: they never cost
/// the rest of the mirror.
///
/// # Errors
/// When the document around them is broken.
pub(crate) fn readable<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<LimitCopy>, D::Error> {
    serde_json::Value::deserialize(deserializer).map(|value| serde_json::from_value(value).ok())
}

/// How the phone's screens write a moment, as patterns with a slot for each
/// part.
#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct ClockCopy {
    /// A moment today.
    time: String,
    /// One within a week.
    weekday_time: String,
    /// Any other.
    date_time: String,
    am: String,
    pm: String,
    /// From Sunday.
    weekdays: [String; 7],
    months: [String; 12],
}

#[cfg(any(target_os = "ios", test))]
mod wording {
    use super::{ClockCopy, LimitCopy};
    use dure_hub_protocol::notice::{LimitFacts, LimitWindow};

    /// A moment as the clock on the phone's wall shows it.
    #[derive(Clone, Copy)]
    pub(crate) struct WallTime {
        /// The calendar day, counted from 1 January 1970.
        pub(super) day: i64,
        pub(super) month: usize,
        pub(super) day_of_month: i32,
        pub(super) weekday: usize,
        pub(super) hour: i32,
        pub(super) minute: i32,
    }

    /// `ms` in the phone's time zone.
    #[cfg(unix)]
    pub(crate) fn wall_time(ms: i64) -> Option<WallTime> {
        let seconds = libc::time_t::try_from(ms.div_euclid(1_000)).ok()?;
        // SAFETY: a `tm` of zeros is valid, its zone's name a null pointer.
        let mut tm: libc::tm = unsafe { std::mem::zeroed() };
        // SAFETY: both point at values that live through the call, which
        // answers null for a moment it can't tell.
        if unsafe { libc::localtime_r(&seconds, &mut tm) }.is_null() {
            return None;
        }
        // SAFETY: as above, a `tm` of zeros is valid.
        let mut midnight: libc::tm = unsafe { std::mem::zeroed() };
        midnight.tm_year = tm.tm_year;
        midnight.tm_mon = tm.tm_mon;
        midnight.tm_mday = tm.tm_mday;
        // SAFETY: `midnight` is a whole date that lives through the call.
        let day = unsafe { libc::timegm(&mut midnight) }.div_euclid(86_400);
        Some(WallTime {
            day,
            month: usize::try_from(tm.tm_mon).ok()?,
            day_of_month: tm.tm_mday,
            weekday: usize::try_from(tm.tm_wday).ok()?,
            hour: tm.tm_hour,
            minute: tm.tm_min,
        })
    }

    /// Without the phone's time zone, the computer's text says it.
    #[cfg(not(unix))]
    pub(crate) fn wall_time(_: i64) -> Option<WallTime> {
        None
    }

    /// `template` with each `{slot}` filled once, so a name is never read as
    /// part of its sentence. None for a slot nothing fills.
    fn fill(template: &str, values: &[(&str, &str)]) -> Option<String> {
        let mut filled = String::new();
        let mut rest = template;
        while let Some((before, after)) = rest.split_once('{') {
            let (slot, after) = after.split_once('}')?;
            filled.push_str(before);
            filled.push_str(values.iter().find(|(name, _)| *name == slot)?.1);
            rest = after;
        }
        filled.push_str(rest);
        Some(filled)
    }

    impl ClockCopy {
        /// Its time today, its weekday and time within a week, else its date
        /// and time, as `momentLabelIn` (`clockMoment.ts`).
        pub(super) fn moment(&self, at: WallTime, now: WallTime) -> Option<String> {
            let pattern = match (at.day - now.day).abs() {
                0 => &self.time,
                1..7 => &self.weekday_time,
                _ => &self.date_time,
            };
            let (period, hour) = if !self.time.contains("{dayPeriod}") {
                ("", at.hour)
            } else {
                let half = if at.hour < 12 { &self.am } else { &self.pm };
                (half.as_str(), (at.hour + 11) % 12 + 1)
            };
            fill(
                pattern,
                &[
                    ("month", self.months.get(at.month)?),
                    ("day", &at.day_of_month.to_string()),
                    ("weekday", self.weekdays.get(at.weekday)?),
                    ("dayPeriod", period),
                    ("hour", &hour.to_string()),
                    ("minute", &format!("{:02}", at.minute)),
                ],
            )
        }
    }

    impl LimitCopy {
        /// What the alert about `count` agents says at `now_ms`. A group's
        /// title says how many stopped. Once the reset has passed no time is
        /// said, nor that anyone goes on at it: only that the account reached
        /// its limit, and that agents with nothing to go on with still wait.
        /// A limit of one model is left out then, since the account may have
        /// room for others. None when the time can't be told or nothing is
        /// left to say: the text says it then.
        pub(crate) fn body(
            &self,
            facts: &LimitFacts,
            count: u16,
            now_ms: i64,
            wall_time: impl Fn(i64) -> Option<WallTime>,
        ) -> Option<String> {
            let account = facts.account.as_deref().unwrap_or(&self.this_account);
            let ahead = facts.resets_at_ms.filter(|at| *at > now_ms);
            let limited = match ahead {
                None if facts.scope.is_some() => None,
                None => Some(fill(&self.unknown_reset, &[("account", account)])?),
                Some(at) => {
                    let limit = match facts.window {
                        LimitWindow::FiveHours => &self.five_hour_limit,
                        LimitWindow::Weekly => &self.weekly_limit,
                        LimitWindow::Usage => &self.usage_limit,
                    };
                    let reset = self.clock.moment(wall_time(at)?, wall_time(now_ms)?)?;
                    let model = facts
                        .scope
                        .as_ref()
                        .map(|scope| scope.name.as_deref().unwrap_or(&self.this_model));
                    Some(fill(
                        model.map_or(&self.account_limited, |_| &self.model_limited),
                        &[
                            ("selected", account),
                            ("limit", limit),
                            ("scope", model.unwrap_or_default()),
                            ("reset", &reset),
                        ],
                    )?)
                }
            };
            let after = match facts.waiting {
                Some(waiting) if waiting == 0 || ahead.is_some() => {
                    Some(self.after_reset(count, waiting)?)
                }
                _ => None,
            };
            let stopped = (count == 1).then(|| self.stopped_one.clone());
            let sentences: Vec<String> = stopped.into_iter().chain(limited).chain(after).collect();
            (!sentences.is_empty()).then(|| sentences.join(" "))
        }

        fn after_reset(&self, count: u16, waiting: u16) -> Option<String> {
            let one = count == 1;
            let template = match waiting {
                0 if one => &self.wait_one,
                0 => &self.wait_many,
                _ if waiting == count && one => &self.resume_one,
                _ if waiting == count => &self.resume_many,
                1 => &self.mixed_one,
                _ => &self.mixed_many,
            };
            fill(template, &[("waiting", &waiting.to_string())])
        }
    }
}
#[cfg(any(target_os = "ios", test))]
pub(crate) use wording::wall_time;

#[cfg(test)]
pub(crate) mod tests {
    use super::wording::WallTime;
    use super::*;
    use dure_hub_protocol::notice::{LimitFacts, LimitWindow};
    use std::collections::BTreeMap;

    /// The table the screen's own test reads too (`limitAlert.test.ts`),
    /// where the desktop's `limitNoticeMessage` says each alert.
    #[derive(Deserialize)]
    #[serde(rename_all = "camelCase")]
    struct Table {
        offset_hours: i64,
        now_ms: i64,
        languages: BTreeMap<String, Language>,
    }

    #[derive(Deserialize)]
    struct Language {
        copy: LimitCopy,
        moments: Vec<(i64, String)>,
        alerts: Vec<Alert>,
    }

    #[derive(Deserialize)]
    struct Alert {
        count: u16,
        facts: LimitFacts,
        body: String,
    }

    fn table() -> Table {
        serde_json::from_str(include_str!("../testdata/limit-alert-v1.json")).unwrap()
    }

    /// The mirror a phone in `language` holds.
    pub(crate) fn copy(language: &str) -> LimitCopy {
        table().languages.remove(language).unwrap().copy
    }

    /// The table's wall clock: a fixed offset, wherever the test runs.
    fn in_table_zone(ms: i64) -> Option<WallTime> {
        let minutes = ms.div_euclid(60_000) + table().offset_hours * 60;
        let day = minutes.div_euclid(24 * 60);
        // 28 December 2026, a Monday, is day 20815.
        let (month, day_of_month) = match day - 20_815 {
            ahead @ 0..=3 => (11, 28 + ahead),
            ahead => (0, ahead - 3),
        };
        let of_day = minutes.rem_euclid(24 * 60);
        Some(WallTime {
            day,
            month,
            day_of_month: day_of_month as i32,
            weekday: (day + 4).rem_euclid(7) as usize,
            hour: (of_day / 60) as i32,
            minute: (of_day % 60) as i32,
        })
    }

    #[test]
    fn an_alert_says_the_desktops_words_in_both_languages() {
        let table = table();
        assert_eq!(table.languages.len(), 2);
        for (
            language,
            Language {
                copy,
                moments,
                alerts,
            },
        ) in table.languages
        {
            for (at, shown) in moments {
                let said = copy.clock.moment(
                    in_table_zone(at).unwrap(),
                    in_table_zone(table.now_ms).unwrap(),
                );
                assert_eq!(said, Some(shown), "{language}");
            }
            assert!(!alerts.is_empty());
            for Alert { count, facts, body } in alerts {
                let said = copy.body(&facts, count, table.now_ms, in_table_zone);
                assert_eq!(said, Some(body), "{language}");
            }
        }
    }

    /// Read at or after the reset, an alert names no time and promises
    /// nothing at it.
    #[test]
    fn an_alert_read_after_the_reset_names_no_time() {
        let reset = table().now_ms;
        let facts = |waiting| LimitFacts::new("Work", "weekly", None, Some(reset), waiting);
        for (language, count, waiting, said) in [
            (
                "en",
                1,
                None,
                "It stopped. Work has reached its usage limit.",
            ),
            (
                "en",
                1,
                Some(1),
                "It stopped. Work has reached its usage limit.",
            ),
            (
                "en",
                1,
                Some(0),
                "It stopped. Work has reached its usage limit. It waits until you give it work.",
            ),
            ("en", 5, Some(2), "Work has reached its usage limit."),
            (
                "ko",
                5,
                Some(0),
                "Work 계정이 사용 한도에 도달했습니다. 모두 새 작업을 줄 때까지 기다립니다.",
            ),
            (
                "ko",
                1,
                Some(1),
                "작업이 멈췄습니다. Work 계정이 사용 한도에 도달했습니다.",
            ),
        ] {
            let facts = facts(waiting).unwrap();
            let at = |now| copy(language).body(&facts, count, now, in_table_zone);
            assert_eq!(at(reset).as_deref(), Some(said));
            assert_eq!(at(reset + 86_400_000).as_deref(), Some(said));
            assert_ne!(at(reset - 1).as_deref(), Some(said));
        }

        // One model's limit is not the account's.
        for (count, waiting, said) in [
            (1, None, Some("It stopped.")),
            (
                1,
                Some(0),
                Some("It stopped. It waits until you give it work."),
            ),
            (5, Some(0), Some("They wait until you give them work.")),
            (5, Some(2), None),
        ] {
            let facts = LimitFacts::new("Work", "weekly", Some("Fable"), Some(reset), waiting);
            let body = copy("en").body(&facts.unwrap(), count, reset, in_table_zone);
            assert_eq!(body.as_deref(), said);
        }
    }

    #[test]
    fn a_time_the_phone_cannot_tell_leaves_the_alert_to_the_text() {
        let facts = LimitFacts::new("Work", "5h", None, Some(2), None).unwrap();
        assert_eq!(facts.window, LimitWindow::FiveHours);
        assert_eq!(copy("en").body(&facts, 1, 1, |_| None), None);
    }

    /// A phone whose own times have no AM and PM.
    #[test]
    fn a_clock_of_twenty_four_hours_keeps_its_hours() {
        let mut clock = copy("en").clock;
        clock.time = "{hour}:{minute}".into();
        let at = in_table_zone(table().now_ms).unwrap();
        assert_eq!(clock.moment(at, at).as_deref(), Some("14:30"));
    }

    /// The phone's zone is its process's: a child process with another one
    /// tells the same moment by that one.
    #[cfg(unix)]
    #[test]
    fn a_moment_is_told_in_the_phones_time_zone() {
        const SAID: &str = "LIMIT_ALERT_WALL_TIME";
        let now = table().now_ms;
        if std::env::var_os(SAID).is_some() {
            let said = copy("en")
                .clock
                .moment(wall_time(now + 3_600_000).unwrap(), wall_time(now).unwrap());
            println!("said {}", said.unwrap());
            return;
        }
        // 05:30 UTC on Monday, and an hour later. POSIX zones need no files.
        for (zone, said) in [
            ("UTC0", "said 6:30 AM"),
            ("KST-9", "said 3:30 PM"),
            ("EST5", "said 1:30 AM"),
            ("XXX5:45", "said Mon 12:45 AM"),
        ] {
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "limit_alert::tests::a_moment_is_told_in_the_phones_time_zone",
                    "--nocapture",
                ])
                .env(SAID, "1")
                .env("TZ", zone)
                .output()
                .unwrap();
            let output = String::from_utf8_lossy(&output.stdout).into_owned();
            assert!(output.contains(said), "{zone}: {output}");
        }
    }
}
