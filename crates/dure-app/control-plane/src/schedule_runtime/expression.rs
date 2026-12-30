//! A schedule's five-field cron expression, and the minutes it is due in on
//! the clock of the schedule's time zone.
use std::str::FromStr;

use chrono::{Datelike, TimeZone, Timelike, Utc};
use chrono_tz::Tz;

use crate::BackendDispatchError;

pub(crate) fn expression_is_due(
    expression: &str,
    timezone: &str,
    minute_ms: i64,
) -> Result<bool, BackendDispatchError> {
    let fields = parse_expression(expression)?;
    let timezone = Tz::from_str(timezone)
        .map_err(|_| BackendDispatchError::from("schedule_timezone_invalid"))?;
    let instant = Utc
        .timestamp_millis_opt(minute_ms)
        .single()
        .ok_or_else(|| BackendDispatchError::from("schedule_time_invalid"))?
        .with_timezone(&timezone);
    let day_of_week = instant.weekday().num_days_from_sunday();
    Ok(fields[0].matches(instant.minute())
        && fields[1].matches(instant.hour())
        && fields[2].matches(instant.day())
        && fields[3].matches(instant.month())
        && (fields[4].matches(day_of_week) || (day_of_week == 0 && fields[4].matches(7))))
}

pub(crate) fn validate_expression(
    expression: &str,
    timezone: &str,
) -> Result<(), BackendDispatchError> {
    parse_expression(expression)?;
    Tz::from_str(timezone).map_err(|_| BackendDispatchError::from("schedule_timezone_invalid"))?;
    Ok(())
}

fn parse_expression(expression: &str) -> Result<[CronField; 5], BackendDispatchError> {
    let parts = expression.split_whitespace().collect::<Vec<_>>();
    if parts.len() != 5 {
        return Err("schedule_expression_invalid".into());
    }
    Ok([
        CronField::parse(parts[0], 0, 59)?,
        CronField::parse(parts[1], 0, 23)?,
        CronField::parse(parts[2], 1, 31)?,
        CronField::parse(parts[3], 1, 12)?,
        CronField::parse(parts[4], 0, 7)?,
    ])
}

#[derive(Clone, Debug)]
struct CronField {
    minimum: u32,
    values: Vec<bool>,
}

impl CronField {
    fn parse(source: &str, minimum: u32, maximum: u32) -> Result<Self, BackendDispatchError> {
        if source.is_empty() || source.len() > 128 {
            return Err("schedule_expression_invalid".into());
        }
        let mut values = vec![false; usize::try_from(maximum - minimum + 1).unwrap_or(0)];
        for part in source.split(',') {
            let (range, step) = part.split_once('/').map_or((part, 1), |(range, step)| {
                (range, step.parse::<u32>().unwrap_or(0))
            });
            if step == 0 {
                return Err("schedule_expression_invalid".into());
            }
            let (start, end) = if range == "*" {
                (minimum, maximum)
            } else if let Some((start, end)) = range.split_once('-') {
                (
                    start
                        .parse::<u32>()
                        .map_err(|_| BackendDispatchError::from("schedule_expression_invalid"))?,
                    end.parse::<u32>()
                        .map_err(|_| BackendDispatchError::from("schedule_expression_invalid"))?,
                )
            } else {
                let value = range
                    .parse::<u32>()
                    .map_err(|_| BackendDispatchError::from("schedule_expression_invalid"))?;
                (value, value)
            };
            if start < minimum || end > maximum || start > end {
                return Err("schedule_expression_invalid".into());
            }
            for value in start..=end {
                if (value - start) % step == 0 {
                    values[usize::try_from(value - minimum).unwrap_or(0)] = true;
                }
            }
        }
        if !values.iter().any(|value| *value) {
            return Err("schedule_expression_invalid".into());
        }
        Ok(Self { minimum, values })
    }

    fn matches(&self, value: u32) -> bool {
        value
            .checked_sub(self.minimum)
            .and_then(|index| usize::try_from(index).ok())
            .and_then(|index| self.values.get(index))
            .copied()
            .unwrap_or(false)
    }
}

#[cfg(any(not(feature = "test-workflow"), feature = "test-service"))]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_same_instant_in_the_selected_timezone() {
        let instant = Utc.with_ymd_and_hms(2026, 8, 17, 0, 0, 0).unwrap();
        let instant = instant.timestamp_millis();
        assert!(expression_is_due("0 9 * * 1-5", "Asia/Seoul", instant).unwrap());
        assert!(!expression_is_due("0 9 * * 1-5", "UTC", instant).unwrap());
    }

    #[test]
    fn rejects_invalid_cron_fields_and_timezones() {
        assert!(parse_expression("0 25 * * *").is_err());
        assert!(validate_expression("0 9 * * 1-5", "local").is_err());
    }
}
