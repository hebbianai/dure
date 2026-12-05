//! When a volume holding registered projects runs short of space, and how one
//! warning covers the whole episode.
//!
//! Only the volume's free space is read, as the disk reclaimer and build
//! storage admission read it; no folder is measured in the background. An
//! episode opens the first time either trigger holds:
//!
//! - **Low**: free space is below the low line, 20 GiB or a tenth of a disk
//!   smaller than 200 GiB ([`GitCheckoutVolume::is_low`]), the line the
//!   desktop's low-disk notice draws.
//! - **Falling fast**: over at least the last half hour (at most the last
//!   hour), free space fell by 5 GiB an hour or more, and at that rate it
//!   reaches the low line within 3 hours.
//!
//! The episode stays open, and nobody is warned again, until free space has
//! stayed at or above twice the low line without falling fast for a whole
//! hour. The next trigger after that opens a new episode.

use std::collections::VecDeque;
use std::time::Duration;

use dure_git_checkout::GitCheckoutVolume;
use serde::{Deserialize, Serialize};

const MINUTE_MS: i64 = 60_000;
const HOUR_MS: i64 = 60 * MINUTE_MS;
const GIB: u64 = 1024 * 1024 * 1024;

/// How often each volume's free space is read. Disks fill over hours.
pub(crate) const SAMPLE_INTERVAL: Duration = Duration::from_secs(5 * 60);
/// The fall rate looks back at most this far ...
const RATE_WINDOW_MS: i64 = HOUR_MS;
/// ... and only once its readings span this long, so one build's burst of
/// temporary files is not taken for a trend.
const MIN_RATE_SPAN_MS: i64 = 30 * MINUTE_MS;
/// Falling fast means at least this much an hour ...
const FAST_FALL_BYTES_PER_HOUR: u64 = 5 * GIB;
/// ... with the low line this close at that rate.
const FALL_HORIZON_MS: i64 = 3 * HOUR_MS;
/// How long free space stays clear of the low line before the episode ends.
const CALM_PERIOD_MS: i64 = HOUR_MS;
/// Clear of the low line means at or above this multiple of it.
const CLEAR_LINE_MULTIPLE: u64 = 2;

/// What opened an episode.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PressureTrigger {
    Low,
    FallingFast,
}

/// One volume's open episode.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PressureEpisode {
    pub(crate) opened_at_ms: i64,
    pub(crate) trigger: PressureTrigger,
}

#[derive(Debug, Eq, PartialEq)]
pub(crate) enum PressureChange {
    Unchanged,
    Opened,
    Closed,
}

/// One volume's recent free space and its episode.
#[derive(Debug, Default)]
pub(crate) struct VolumePressure {
    /// `(read at, free bytes)`, oldest first, within the rate window.
    readings: VecDeque<(i64, u64)>,
    episode: Option<PressureEpisode>,
    /// Since when free space has been clear of the low line and not falling.
    calm_since_ms: Option<i64>,
}

impl VolumePressure {
    /// An episode that was open before the control plane restarted stays
    /// open; its warnings were already sent.
    pub(crate) fn resumed(episode: PressureEpisode) -> Self {
        Self {
            episode: Some(episode),
            ..Self::default()
        }
    }

    pub(crate) fn episode(&self) -> Option<&PressureEpisode> {
        self.episode.as_ref()
    }

    /// Records one reading of the volume.
    pub(crate) fn observe(&mut self, at_ms: i64, volume: &GitCheckoutVolume) -> PressureChange {
        self.readings.push_back((at_ms, volume.free_bytes));
        while self
            .readings
            .front()
            .is_some_and(|(read_at, _)| at_ms - read_at > RATE_WINDOW_MS)
        {
            self.readings.pop_front();
        }
        let falling_fast = self.fast_fall_per_hour(at_ms, volume).is_some();
        if self.episode.is_none() {
            let trigger = if volume.is_low() {
                PressureTrigger::Low
            } else if falling_fast {
                PressureTrigger::FallingFast
            } else {
                return PressureChange::Unchanged;
            };
            self.episode = Some(PressureEpisode {
                opened_at_ms: at_ms,
                trigger,
            });
            self.calm_since_ms = None;
            return PressureChange::Opened;
        }
        let clear = volume.free_bytes >= volume.low_line().saturating_mul(CLEAR_LINE_MULTIPLE);
        if !clear || falling_fast || volume.is_low() {
            self.calm_since_ms = None;
            return PressureChange::Unchanged;
        }
        let calm_since = *self.calm_since_ms.get_or_insert(at_ms);
        if at_ms - calm_since < CALM_PERIOD_MS {
            return PressureChange::Unchanged;
        }
        self.episode = None;
        self.calm_since_ms = None;
        PressureChange::Closed
    }

    /// How many bytes an hour free space falls, when it falls fast enough to
    /// reach the low line within the horizon.
    pub(crate) fn fast_fall_per_hour(&self, at_ms: i64, volume: &GitCheckoutVolume) -> Option<u64> {
        let (oldest_at, oldest_free) = *self.readings.front()?;
        let span_ms = at_ms - oldest_at;
        if span_ms < MIN_RATE_SPAN_MS {
            return None;
        }
        let fallen = oldest_free.checked_sub(volume.free_bytes)?;
        let per_hour = u128::from(fallen) * u128::from(HOUR_MS.unsigned_abs())
            / u128::from(span_ms.unsigned_abs());
        let above_low = u128::from(volume.free_bytes.saturating_sub(volume.low_line()));
        let reaches_low = above_low * u128::from(HOUR_MS.unsigned_abs())
            <= per_hour * u128::from(FALL_HORIZON_MS.unsigned_abs());
        (per_hour >= u128::from(FAST_FALL_BYTES_PER_HOUR) && reaches_low)
            .then(|| u64::try_from(per_hour).unwrap_or(u64::MAX))
    }
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GiB", bytes as f64 / GIB as f64)
}

/// The warning a lead receives: a title and its Markdown body.
pub(crate) fn warning_message(
    trigger: PressureTrigger,
    volume: &GitCheckoutVolume,
    fall_per_hour: Option<u64>,
    project_names: &[String],
) -> (String, String) {
    let title = match trigger {
        PressureTrigger::Low => "Disk space is low on this host",
        PressureTrigger::FallingFast => "Disk space is falling fast on this host",
    };
    let mut body = format!(
        "Free space on the volume holding {} is **{} of {}**.",
        project_names.join(", "),
        gib(volume.free_bytes),
        gib(volume.total_bytes),
    );
    if let Some(per_hour) = fall_per_hour.filter(|per_hour| *per_hour > 0) {
        let hours = volume.free_bytes.saturating_sub(volume.low_line()) as f64 / per_hour as f64;
        body.push_str(&format!(
            " It is falling about {} an hour, which reaches {} in about {:.1} hours.",
            gib(per_hour),
            gib(volume.low_line()),
            hours,
        ));
    }
    body.push_str(&format!(
        " Builds in these projects' worktrees fail with \"No space left on device\" when it runs out.\n\n\
         - `dure storage` shows which worktrees hold the build output.\n\
         - `dure storage reclaim --yes` removes the finished worktrees Dure created; branches and commits are kept.\n\n\
         This is the only warning until free space has stayed above {} for an hour.",
        gib(volume.low_line().saturating_mul(CLEAR_LINE_MULTIPLE)),
    ));
    (title.to_owned(), body)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISK: u64 = 1000 * GIB;
    const MINUTE: i64 = MINUTE_MS;

    fn volume(free_gib: u64) -> GitCheckoutVolume {
        GitCheckoutVolume {
            id: "volume".into(),
            free_bytes: free_gib * GIB,
            total_bytes: DISK,
        }
    }

    /// Readings every five minutes from `start`, one per free-space value.
    fn read(pressure: &mut VolumePressure, start: i64, free_gib: &[u64]) -> Vec<PressureChange> {
        free_gib
            .iter()
            .enumerate()
            .map(|(index, free)| {
                pressure.observe(start + index as i64 * 5 * MINUTE, &volume(*free))
            })
            .collect()
    }

    #[test]
    fn low_free_space_opens_one_episode_at_once() {
        let mut pressure = VolumePressure::default();
        assert_eq!(read(&mut pressure, 0, &[25]), [PressureChange::Unchanged]);
        assert_eq!(
            read(&mut pressure, 5 * MINUTE, &[19]),
            [PressureChange::Opened]
        );
        assert_eq!(
            pressure.episode(),
            Some(&PressureEpisode {
                opened_at_ms: 5 * MINUTE,
                trigger: PressureTrigger::Low
            })
        );
        assert!(
            read(&mut pressure, 10 * MINUTE, &[18, 15, 25, 19])
                .iter()
                .all(|change| *change == PressureChange::Unchanged),
            "nothing reopens while the episode lasts"
        );
    }

    #[test]
    fn a_steady_fall_toward_the_low_line_opens_an_episode_after_half_an_hour() {
        // 15 GiB an hour from 120 GiB free: 1.25 GiB every five minutes.
        let mut pressure = VolumePressure::default();
        let free: Vec<u64> = (0..13).map(|step| 120 - step * 5 / 4).collect();
        let changes = read(&mut pressure, 0, &free);
        // The low line (20 GiB) is 3 hours away at 15 GiB an hour once free
        // space is at 65 GiB: well after the half hour the rate needs.
        let opened = changes
            .iter()
            .position(|change| *change == PressureChange::Opened);
        assert_eq!(opened, None, "105 GiB free is more than 3 hours away");
        // From 60 GiB, 53 GiB is left after half an hour: 33 GiB above the
        // line at 14 GiB an hour is under 3 hours.
        let mut pressure = VolumePressure::default();
        let free: Vec<u64> = (0..8).map(|step| 60 - step * 5 / 4).collect();
        let changes = read(&mut pressure, 0, &free);
        assert_eq!(
            changes
                .iter()
                .position(|change| *change == PressureChange::Opened),
            Some(6),
            "the first reading half an hour after the first"
        );
        assert_eq!(
            pressure.episode().unwrap().trigger,
            PressureTrigger::FallingFast
        );
        assert_eq!(
            pressure.fast_fall_per_hour(30 * MINUTE, &volume(free[6])),
            Some(14 * GIB)
        );
    }

    #[test]
    fn a_slow_fall_or_a_rise_is_not_falling_fast() {
        let mut slow = VolumePressure::default();
        // 4 GiB an hour.
        assert!(
            read(
                &mut slow,
                0,
                &[30, 30, 29, 29, 29, 28, 28, 28, 27, 27, 27, 26, 26]
            )
            .iter()
            .all(|change| *change == PressureChange::Unchanged)
        );
        let mut rising = VolumePressure::default();
        assert!(
            read(&mut rising, 0, &[30, 25, 22, 30, 35, 40, 45])
                .iter()
                .all(|change| *change == PressureChange::Unchanged)
        );
    }

    #[test]
    fn the_episode_ends_after_an_hour_clear_of_twice_the_low_line() {
        let mut pressure = VolumePressure::default();
        assert_eq!(read(&mut pressure, 0, &[15]), [PressureChange::Opened]);
        // Above the low line but below twice it (40 GiB): still the episode.
        assert!(
            read(&mut pressure, 5 * MINUTE, &[30; 13])
                .iter()
                .all(|change| *change == PressureChange::Unchanged)
        );
        // Clear of 40 GiB, but dipping back below once restarts the hour.
        let start = 70 * MINUTE;
        let mut free = vec![60; 6];
        free.push(35);
        free.extend([60; 13]);
        let changes = read(&mut pressure, start, &free);
        assert_eq!(
            changes
                .iter()
                .position(|change| *change == PressureChange::Closed),
            Some(19),
            "an hour after the dip ended: twelve readings later"
        );
        assert_eq!(pressure.episode(), None);
        // Running low again is a new episode.
        let next = start + free.len() as i64 * 5 * MINUTE;
        assert_eq!(read(&mut pressure, next, &[10]), [PressureChange::Opened]);
    }

    #[test]
    fn a_resumed_episode_stays_open() {
        let mut pressure = VolumePressure::resumed(PressureEpisode {
            opened_at_ms: 0,
            trigger: PressureTrigger::Low,
        });
        assert_eq!(
            read(&mut pressure, MINUTE, &[10]),
            [PressureChange::Unchanged]
        );
        assert!(pressure.episode().is_some());
    }

    #[test]
    fn the_warning_names_the_projects_space_rate_and_commands() {
        let (title, body) = warning_message(
            PressureTrigger::FallingFast,
            &volume(65),
            Some(15 * GIB),
            &["Dure".into(), "Tools".into()],
        );
        assert_eq!(title, "Disk space is falling fast on this host");
        assert_eq!(
            body,
            "Free space on the volume holding Dure, Tools is **65.0 GiB of 1000.0 GiB**. \
             It is falling about 15.0 GiB an hour, which reaches 20.0 GiB in about 3.0 hours. \
             Builds in these projects' worktrees fail with \"No space left on device\" when it runs out.\n\n\
             - `dure storage` shows which worktrees hold the build output.\n\
             - `dure storage reclaim --yes` removes the finished worktrees Dure created; branches and commits are kept.\n\n\
             This is the only warning until free space has stayed above 40.0 GiB for an hour."
        );
        let (title, body) =
            warning_message(PressureTrigger::Low, &volume(12), None, &["Dure".into()]);
        assert_eq!(title, "Disk space is low on this host");
        assert!(body.starts_with(
            "Free space on the volume holding Dure is **12.0 GiB of 1000.0 GiB**. Builds"
        ));
    }
}
